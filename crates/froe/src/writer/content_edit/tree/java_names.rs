//! What Oak's commit makes of a node whose name only Java can hold
//! ([`crate::java_name`]): a folder an absolute intermediate path cut
//! inside a supplementary character leaves directly below an authorizable
//! root (`write-user-management.md` §2.3).
//!
//! The commit's hooks never see the session's Java string. `Commit.apply`
//! hands them `SegmentNodeBuilder.getNodeState()`, the state the segment
//! writer has just written, so every hook reads the key back decoded — `?`
//! in place of the lone surrogate — and looks children up by that decoded
//! name. Where the name lands decides the commit (verified in the image):
//!
//! * the root's **only** child: the template stores the name itself and
//!   `getChildNode` compares it, so the decoded name finds the folder and
//!   the commit goes through with the folder named by its stored form;
//! * one child **among several**: the map entry carries the hash of the
//!   Java string, which the decoded name never matches (the two differ in
//!   one unit, by an odd multiple of an odd power of 31). The first hook,
//!   `VersionEditor`, enters every added node with `node.child(name)`,
//!   which misses and adds an empty node of the decoded name — or enters a
//!   node already stored under it — mirroring the folder's subtree in empty
//!   nodes. `TypeEditor` then gives the first new one the default type of
//!   its parent's definition (`rep:User` below a `rep:AuthorizableFolder`),
//!   whose mandatory properties it lacks: `OakConstraint0021`.
//!
//! [`EditTree::settle_java_names`] puts the session in that state before
//! it is written, so the stages after it judge what Oak's hooks judge. The
//! folder itself is dropped from the many-child case: in a leaf map Oak's
//! writer replaces it (its leaf merge keys entries by decoded name), and
//! elsewhere it is a valid subtree `TypeEditor` passes before or after the
//! mirror fails.

use crate::writer::content_edit::model::TypedValue;
use crate::writer::content_edit::problem::EditResult;
use crate::writer::content_edit::users::{GROUPS_PATH, USERS_PATH};

use super::{CHILD_ORDER, EditTree, EditedChild, present_child_names};

impl EditTree<'_> {
    /// Settles every Java-only name below the authorizable roots as the
    /// commit Oak makes of this session does (module documentation).
    pub(crate) fn settle_java_names(&mut self) -> EditResult<()> {
        for root in [USERS_PATH, GROUPS_PATH] {
            let segments: Vec<&str> = root[1..].split('/').collect();
            self.settle_below(&segments)?;
        }
        Ok(())
    }

    /// A root flush writes the session's state and rebases its builders on
    /// it: the folder a Java string names is then the root's single child,
    /// read back as its stored form, or an entry under a hash no name
    /// finds — a *stale* name the commit still settles, which a later
    /// lookup of the same Java string misses as Oak's does. An authorizable
    /// created below it is disconnected (`users::find`).
    pub(crate) fn settle_flushed_java_names(&mut self) -> EditResult<()> {
        let flushes = self.session.flushes();
        let provider = self.provider();
        for root in [USERS_PATH, GROUPS_PATH] {
            let segments: Vec<&str> = root[1..].split('/').collect();
            let Some(parent) = self.node_at_segments(&segments, false)? else {
                continue;
            };
            let live: Vec<String> = parent
                .children
                .iter()
                .filter(|(name, child)| {
                    matches!(child, EditedChild::Present(_))
                        && crate::java_name::decode(name).is_some_and(|java| !java.stale)
                })
                .map(|(name, _)| name.clone())
                .collect();
            let single = present_child_names(provider, parent)?.len() == 1;
            for name in live {
                let renamed = if single {
                    crate::java_name::stored_form(&name).into_owned()
                } else {
                    crate::java_name::stale_name(&crate::java_name::java_units(&name), flushes)
                };
                if let Some(child) = parent.children.remove(&name) {
                    parent.children.insert(renamed, child);
                }
            }
        }
        Ok(())
    }

    /// The root flushes the session has made.
    pub(crate) fn flushes(&self) -> u32 {
        self.session.flushes()
    }

    fn settle_below(&mut self, segments: &[&str]) -> EditResult<()> {
        let provider = self.provider();
        let Some(parent) = self.node_at_segments(segments, false)? else {
            return Ok(());
        };
        let java: Vec<String> = parent
            .children
            .iter()
            .filter(|(name, child)| {
                matches!(child, EditedChild::Present(_)) && crate::java_name::is_java_only(name)
            })
            .map(|(name, _)| name.clone())
            .collect();
        if java.is_empty() {
            return Ok(());
        }
        rename_in_child_order(parent);
        if present_child_names(provider, parent)?.len() == 1 {
            // The template's single child: stored and found as its stored
            // form.
            let name = &java[0];
            let stored = crate::java_name::stored_form(name).into_owned();
            if let Some(child) = parent.children.remove(name) {
                parent.children.insert(stored, child);
            }
            return Ok(());
        }
        for name in &java {
            let stored = crate::java_name::stored_form(name).into_owned();
            let mut source: Vec<String> = segments.iter().map(|s| (*s).to_owned()).collect();
            source.push(name.clone());
            let mut target: Vec<String> = segments.iter().map(|s| (*s).to_owned()).collect();
            target.push(stored);
            self.mirror(&source, &target)?;
            if let Some(parent) = self.node_at_segments(segments, false)? {
                parent.children.remove(name);
            }
        }
        Ok(())
    }

    /// `VersionEditor`'s `node.child(name)` along the subtree at `source`
    /// (its added, visible nodes), entering or adding empty nodes at
    /// `target`.
    fn mirror(&mut self, source: &[String], target: &[String]) -> EditResult<()> {
        let provider = self.provider();
        let target_segments: Vec<&str> = target.iter().map(String::as_str).collect();
        self.node_at_segments(&target_segments, true)?;
        let source_segments: Vec<&str> = source.iter().map(String::as_str).collect();
        let children = match self.node_at_segments(&source_segments, false)? {
            Some(node) => present_child_names(provider, node)?,
            None => Vec::new(),
        };
        for child in children {
            if child.starts_with(':') {
                continue;
            }
            let mut from = source.to_vec();
            from.push(child.clone());
            let mut to = target.to_vec();
            to.push(child);
            self.mirror(&from, &to)?;
        }
        Ok(())
    }
}

/// A Java-only name in an orderable parent's `:childOrder` is a `NAME`
/// value the writer stores as `getBytes(UTF_8)` encodes it.
fn rename_in_child_order(parent: &mut super::EditedNode) {
    if let Some(Some(order)) = parent.properties.get_mut(CHILD_ORDER)
        && order.values().iter().any(
            |value| matches!(value, TypedValue::Name(name) if crate::java_name::is_java_only(name)),
        )
    {
        let names: Vec<String> = order
            .values()
            .iter()
            .filter_map(|value| match value {
                TypedValue::Name(name) => Some(crate::java_name::stored_form(name).into_owned()),
                _ => None,
            })
            .collect();
        *order = super::names_property(names);
    }
}
