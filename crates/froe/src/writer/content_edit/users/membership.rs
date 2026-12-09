//! Group membership by ID (`write-user-management.md` §3):
//! `GroupImpl.updateMembers` with the besteffort import behaviour, and
//! `MembershipWriter.addMembers` / `removeMembers`.
//!
//! A member is stored as its content ID in the multi-valued
//! `WEAKREFERENCE` `rep:members` — at most 100 values on the group node,
//! the rest on overflow nodes `rep:membersList/0`, `1`, … The order of the
//! values is content: new IDs are appended in Java `HashMap` (one chunk) or
//! `HashSet` (one per overflow chunk) iteration order, which
//! [`crate::java_hash`] replays. A collection that would hold a tree bin is
//! refused (**R-um-hash-order**), and so is a tie between overflow
//! candidates whose order the session changed (**R-um-member-tiebreak**).

use crate::content::property::PropertyType;
use crate::java_hash::{JavaHashMap, JavaHashSet};
use crate::writer::content_edit::access_control::value_text;
use crate::writer::content_edit::model::{ContentPath, TypedProperty, TypedValue};
use crate::writer::content_edit::problem::{EditError, EditResult};
use crate::writer::content_edit::tree::EditTree;

use super::content_identifier::content_identifier;
use super::{Authorizable, EVERYONE, MEMBERS, MEMBERS_LIST, UserEventKind};

/// `MembershipWriter.DEFAULT_MEMBERSHIP_THRESHOLD`.
const THRESHOLD: usize = 100;

/// `NT_REP_MEMBER_REFERENCES_LIST`.
const MEMBER_REFERENCES_LIST_TYPE: &str = "rep:MemberReferencesList";

/// `NT_REP_MEMBER_REFERENCES`.
const MEMBER_REFERENCES_TYPE: &str = "rep:MemberReferences";

/// `Group.addMembers(ids…)`: the IDs Oak returns as failed are reported.
pub(super) fn add_members(
    tree: &mut EditTree<'_>,
    id: &str,
    group: &Authorizable,
    members: &[String],
) -> EditResult<()> {
    let failed = update_members(tree, group, members, Direction::Add)?;
    report(tree, id, group, UserEventKind::MembersNotAdded, &failed);
    Ok(())
}

/// `Group.removeMembers(ids…)`: the IDs Oak returns as failed are
/// reported.
pub(super) fn remove_members(
    tree: &mut EditTree<'_>,
    id: &str,
    group: &Authorizable,
    members: &[String],
) -> EditResult<()> {
    let failed = update_members(tree, group, members, Direction::Remove)?;
    report(tree, id, group, UserEventKind::MembersNotRemoved, &failed);
    Ok(())
}

fn report(
    tree: &mut EditTree<'_>,
    id: &str,
    group: &Authorizable,
    kind: UserEventKind,
    failed: &[String],
) {
    if !failed.is_empty() {
        tree.user_state()
            .report(kind, id, &group.path, Some(failed.join(",")));
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Direction {
    Add,
    Remove,
}

/// `GroupImpl.updateMembers` (§3.2 steps 1–4): the failed IDs, in the
/// order the operation named them.
fn update_members(
    tree: &mut EditTree<'_>,
    group: &Authorizable,
    members: &[String],
    direction: Direction,
) -> EditResult<Vec<String>> {
    if group.principal().as_deref() == Some(EVERYONE) {
        return Ok(distinct(members));
    }
    // `1 + (int) (ids.length / 0.75f)`: `4n / 3` rounded down, which the
    // `float` division gives exactly for any batch-sized `n` (below 2²⁰).
    let capacity = 1 + members.len() * 4 / 3;
    let mut update: JavaHashMap<String> = JavaHashMap::with_initial_capacity(capacity);
    for member in members {
        if *member != group.id {
            update.insert(content_identifier(member), member.clone());
        }
    }
    if update.was_treeified() {
        return Err(hash_order(&group.path));
    }
    // A valid ID leaves `failedIds`; only the group's own ID stays.
    let mut failed: Vec<String> = distinct(members)
        .into_iter()
        .filter(|member| *member == group.id)
        .collect();
    if update.len() > 0 {
        let writer_failed = match direction {
            Direction::Add => write_added(tree, &group.path, &mut update)?,
            Direction::Remove => write_removed(tree, &group.path, &mut update)?,
        };
        for member in writer_failed {
            if !failed.contains(&member) {
                failed.push(member);
            }
        }
    }
    failed.sort_by_key(|member| members.iter().position(|named| named == member));
    Ok(failed)
}

/// The IDs, each once, in first-named order.
fn distinct(members: &[String]) -> Vec<String> {
    let mut distinct: Vec<String> = Vec::with_capacity(members.len());
    for member in members {
        if !distinct.contains(member) {
            distinct.push(member.clone());
        }
    }
    distinct
}

/// **R-um-hash-order**: a Java hash collection would hold a tree bin.
fn hash_order(path: &ContentPath) -> EditError {
    EditError::rule(
        "R-um-hash-order",
        path.as_str(),
        "a Java hash collection of the member IDs would treeify a bucket; froe does not \
         reproduce that iteration order (probability below one in a billion)",
    )
}

/// One tree that can hold `rep:members`: the group node, or an overflow
/// node.
struct Holder {
    path: ContentPath,
    values: Option<Vec<String>>,
}

/// The group node, then the children of `rep:membersList` in
/// `getChildren()` order, each with its `rep:members` values; and whether
/// that order is the session's rather than the stored one.
fn holders(tree: &EditTree<'_>, group: &ContentPath) -> EditResult<(Vec<Holder>, bool)> {
    let mut holders = vec![Holder {
        path: group.clone(),
        values: members_of(tree, group)?,
    }];
    let list = group.stored_child(MEMBERS_LIST);
    let (names, transient) = if !tree.exists(&list)? {
        (Vec::new(), false)
    } else if !tree.is_changed_in_session(&list)
        && let Some(stored) = tree.stored_view(&list)?
    {
        let names = stored
            .child_node_entries()?
            .into_iter()
            .map(|(name, _)| name)
            .filter(|name| !name.starts_with(':'))
            .collect();
        (names, false)
    } else {
        (tree.visible_child_names(&list)?, true)
    };
    for name in names {
        let path = list.stored_child(&name);
        holders.push(Holder {
            values: members_of(tree, &path)?,
            path,
        });
    }
    Ok((holders, transient))
}

/// The `rep:members` values of the node at `path`, read as strings.
fn members_of(tree: &EditTree<'_>, path: &ContentPath) -> EditResult<Option<Vec<String>>> {
    Ok(tree
        .property(path, MEMBERS)?
        .map(|property| property.values().iter().filter_map(value_text).collect()))
}

/// `MembershipWriter.addMembers` (§3.2): the IDs already members are
/// returned; the rest are appended to the best candidate, or chunked onto
/// new overflow nodes.
fn write_added(
    tree: &mut EditTree<'_>,
    group: &ContentPath,
    update: &mut JavaHashMap<String>,
) -> EditResult<Vec<String>> {
    let (holders, transient) = holders(tree, group)?;
    let mut failed = Vec::new();
    let mut best: Option<(usize, usize)> = None;
    let mut counts = Vec::new();
    for (position, holder) in holders.iter().enumerate() {
        if update.len() == 0 {
            break;
        }
        let Some(values) = &holder.values else {
            continue;
        };
        let mut walked = 0;
        for value in values {
            if let Some(member) = update.remove(value) {
                failed.push(member);
                if update.len() == 0 {
                    break;
                }
            }
            walked += 1;
        }
        counts.push((position, walked));
        if walked < best.map_or(THRESHOLD, |(_, count)| count) {
            best = Some((position, walked));
        }
    }
    if update.len() == 0 {
        return Ok(failed);
    }
    if transient
        && let Some((best_position, best_count)) = best
        && best_position > 0
        && counts
            .iter()
            .filter(|(position, count)| *position > 0 && *count == best_count)
            .count()
            > 1
    {
        return Err(EditError::rule(
            "R-um-member-tiebreak",
            group.as_str(),
            "overflow nodes of rep:membersList tie for the fewest members, and the session \
             changed rep:membersList, whose transient child order froe does not reproduce",
        ));
    }
    let keys: Vec<String> = update.keys().map(str::to_owned).collect();
    let (mut target, mut values) = match best {
        Some((position, _)) => (
            holders[position].path.clone(),
            holders[position].values.clone().unwrap_or_default(),
        ),
        None if holders[0].values.is_none() => (group.clone(), Vec::new()),
        None => (new_overflow_node(tree, group)?, Vec::new()),
    };
    if values.len() + keys.len() <= THRESHOLD {
        values.extend(keys);
        tree.write_property(&target, MEMBERS, Some(weak_references(values)))?;
        return Ok(failed);
    }
    let mut remaining = keys.into_iter().peekable();
    loop {
        let mut chunk = JavaHashSet::new();
        while values.len() + chunk.len() < THRESHOLD {
            let Some(key) = remaining.next() else {
                break;
            };
            chunk.insert(key);
        }
        if chunk.was_treeified() {
            return Err(hash_order(group));
        }
        values.extend(chunk.iter().map(str::to_owned));
        tree.write_property(&target, MEMBERS, Some(weak_references(values)))?;
        if remaining.peek().is_none() {
            return Ok(failed);
        }
        target = new_overflow_node(tree, group)?;
        values = Vec::new();
    }
}

/// `MembershipWriter.removeMembers` (§3.4): each holder loses the values
/// it holds; an emptied group property is removed, an emptied overflow
/// node removed whole. The IDs no holder held are returned.
fn write_removed(
    tree: &mut EditTree<'_>,
    group: &ContentPath,
    update: &mut JavaHashMap<String>,
) -> EditResult<Vec<String>> {
    let (holders, _) = holders(tree, group)?;
    for holder in holders {
        if update.len() == 0 {
            break;
        }
        let Some(mut values) = holder.values else {
            continue;
        };
        let keys: Vec<String> = update.keys().map(str::to_owned).collect();
        for key in keys {
            if values.is_empty() {
                break;
            }
            if let Some(position) = values.iter().position(|value| *value == key) {
                values.remove(position);
                update.remove(&key);
            }
        }
        if !values.is_empty() {
            tree.write_property(&holder.path, MEMBERS, Some(weak_references(values)))?;
        } else if holder.path == *group {
            tree.write_property(&holder.path, MEMBERS, None)?;
        } else {
            tree.remove_tree(&holder.path)?;
        }
    }
    Ok(update.iter().map(|(_, member)| member.clone()).collect())
}

/// `createMemberRefTree`: `rep:membersList` when missing, then a child
/// named by the smallest unused non-negative integer.
fn new_overflow_node(tree: &mut EditTree<'_>, group: &ContentPath) -> EditResult<ContentPath> {
    let list = group.stored_child(MEMBERS_LIST);
    if !tree.exists(&list)? {
        tree.add_typed_child(group, MEMBERS_LIST, MEMBER_REFERENCES_LIST_TYPE)?;
    }
    let mut number: u64 = 0;
    while tree.exists(&list.stored_child(&number.to_string()))? {
        number += 1;
    }
    tree.add_typed_child(&list, &number.to_string(), MEMBER_REFERENCES_TYPE)
}

/// A multi-valued `WEAKREFERENCE` property: what `PropertyBuilder.array`
/// and `PropertyBuilder.copy(Type.WEAKREFERENCE, …)` build.
fn weak_references(values: Vec<String>) -> TypedProperty {
    TypedProperty::multiple(
        PropertyType::WeakReference,
        values.into_iter().map(TypedValue::WeakReference).collect(),
    )
    .unwrap_or_else(|_| unreachable!("every value is a WEAKREFERENCE"))
}
