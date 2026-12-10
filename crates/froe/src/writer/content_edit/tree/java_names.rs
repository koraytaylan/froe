//! What Oak's writes make of a node whose name only Java can hold
//! ([`crate::java_name`]): a folder an absolute intermediate path cut
//! inside a supplementary character leaves directly below an authorizable
//! root (`write-user-management.md` §2.3).
//!
//! The segment writer stores the key decoded — `?` in place of the lone
//! surrogate — under the hash of the Java string, so nothing finds the
//! entry by either name afterwards: not the session once a root flush
//! rebased it on the written state, not the commit's hooks, which read the
//! state `Commit.apply` wrote. A later write that rebuilds the entry's leaf
//! hashes it anew from the decoded key and makes it an ordinary child; a
//! template (the root's only child) stores the key itself, which the
//! decoded name finds. [`super::oak_map`] replays every write of the
//! roots' child maps — each root flush (`replay_flushes`), then the
//! commit's — and this module names the overlay's children as Oak's
//! session and hooks find them: an entry its decoded name finds by that
//! name, any other by a *stale* Java-only name nothing looks up.
//!
//! The commit's first hook, `VersionEditor`, enters every added child with
//! `node.child(name)`: an entry its decoded name does not find makes it
//! enter the one that name finds, or add an empty node of that name, and
//! mirror the entry's subtree there in empty nodes. Its output is written
//! once more (`settle_java_names`), and the hooks after it judge that
//! state: `TypeEditor` refuses an empty node (`OakConstraint0021` for one
//! directly below the root, typed by default `rep:User`; `0001` for one
//! below an added folder).

use std::collections::BTreeMap;

use crate::content::map::map_layout;
use crate::content::node::NodeState;
use crate::content::template::ChildNodeArity;
use crate::writer::content_edit::problem::{EditError, EditResult};
use crate::writer::content_edit::users::{GROUPS_PATH, USERS_PATH};

use super::oak_map::{Children, Tie};
use super::{EditTree, EditedNode, detach_child, present_child_names};

/// The authorizable roots' children as Oak last wrote them in this
/// session, and the sequence telling stale names apart.
#[derive(Clone, Debug, Default)]
pub(crate) struct WrittenRoots {
    roots: BTreeMap<&'static str, Children>,
    sequence: u32,
}

fn segments(root: &str) -> Vec<&str> {
    root[1..].split('/').collect()
}

fn tie(root: &str, Tie(name): Tie) -> EditError {
    EditError::rule(
        "R-um-java-order",
        root,
        format!(
            "two entries {name} of one map leaf share their hash: Oak orders them by record \
             identifiers its random segment identifiers decide"
        ),
    )
}

impl EditTree<'_> {
    /// A query through the session's root (`MutableRoot.getQueryEngine`):
    /// with pending changes, a root flush.
    pub(crate) fn query(&mut self) -> EditResult<()> {
        self.session.query();
        self.replay_flushes()
    }

    /// Replays the root flushes made since the last call on the
    /// authorizable roots' children.
    pub(crate) fn replay_flushes(&mut self) -> EditResult<()> {
        for flushed in self.session.take_flushed() {
            for (root, keys) in flushed {
                if !keys.is_empty() {
                    self.rewrite_root(root, &keys)?;
                }
            }
        }
        Ok(())
    }

    /// The save: the commit writes the session's state, `VersionEditor`
    /// mirrors what its lookups miss, and its output is written again —
    /// the state every later hook reads (module documentation).
    pub(crate) fn settle_java_names(&mut self) -> EditResult<()> {
        self.replay_flushes()?;
        for root in [USERS_PATH, GROUPS_PATH] {
            let Some(present) = self.present_names(root)? else {
                continue;
            };
            if !present
                .iter()
                .any(|name| crate::java_name::is_java_only(name))
            {
                continue;
            }
            let path = crate::writer::content_edit::model::ContentPath::parse(root)
                .unwrap_or_else(|_| unreachable!("an authorizable root is a valid path"));
            let keys = self.session.touched_names(&path);
            let written = if keys.is_empty() {
                self.written_children(root)?
            } else {
                self.rewrite_root(root, &keys)?
            };
            let Some(written) = written else {
                continue;
            };
            let mut targets: Vec<String> = Vec::new();
            for entry in written.entries() {
                if written.is_found(&entry) {
                    continue;
                }
                if self.mirror(
                    root,
                    std::slice::from_ref(&entry.child),
                    std::slice::from_ref(&entry.name),
                )? && !targets.contains(&entry.name)
                {
                    targets.push(entry.name);
                }
            }
            if !targets.is_empty() {
                let present = self.present_names(root)?.unwrap_or_default();
                let after = written
                    .write(&targets, &present)
                    .map_err(|t| tie(root, t))?;
                let after = self.place(root, &after)?;
                self.java_names.roots.insert(root, after);
            }
        }
        Ok(())
    }

    /// The root flushes the session has made.
    pub(crate) fn flushes(&self) -> u32 {
        self.session.flushes()
    }

    /// Whether the `count`-th next counted update flushes the root.
    pub(crate) fn flushes_at_update(&self, count: u32) -> bool {
        self.session.flushes_at_update(count)
    }

    /// The children `root` has in the session; `None` without the root.
    fn present_names(&mut self, root: &str) -> EditResult<Option<Vec<String>>> {
        let provider = self.provider();
        match self.node_at_segments(&segments(root), false)? {
            Some(node) => Ok(Some(present_child_names(provider, node)?)),
            None => Ok(None),
        }
    }

    /// `root`'s children as last written: the stored node's until a write.
    fn written_children(&mut self, root: &'static str) -> EditResult<Option<Children>> {
        if let Some(children) = self.java_names.roots.get(root) {
            return Ok(Some(children.clone()));
        }
        let provider = self.provider();
        let Some(node) = self.node_at_segments(&segments(root), false)? else {
            return Ok(None);
        };
        let Some(base) = node.base else {
            return Ok(Some(Children::Template(None)));
        };
        let state = NodeState::new(provider, base);
        let children = match &state.template()?.child_arity {
            ChildNodeArity::Zero => Children::stored(None, None),
            ChildNodeArity::One { child_name } => Children::stored(Some(child_name), None),
            ChildNodeArity::Many => Children::stored(
                None,
                Some(map_layout(provider, state.child_map_identifier()?)?),
            ),
        };
        Ok(Some(children))
    }

    /// One write of `root` whose builder touched `keys`, the overlay named
    /// after it.
    fn rewrite_root(
        &mut self,
        root: &'static str,
        keys: &[String],
    ) -> EditResult<Option<Children>> {
        let Some(before) = self.written_children(root)? else {
            return Ok(None);
        };
        let present = self.present_names(root)?.unwrap_or_default();
        let after = before.write(keys, &present).map_err(|t| tie(root, t))?;
        let after = self.place(root, &after)?;
        self.java_names.roots.insert(root, after.clone());
        Ok(Some(after))
    }

    /// Names `root`'s overlay children as `children` holds them: an entry
    /// its decoded name finds by that name, any other by a stale name; a
    /// child no entry holds is gone (a rebuilt leaf keeps one entry per
    /// decoded name).
    fn place(&mut self, root: &str, children: &Children) -> EditResult<Children> {
        let entries = children.entries();
        let mut renames: BTreeMap<String, String> = BTreeMap::new();
        for entry in &entries {
            let name = if children.is_found(entry) {
                entry.name.clone()
            } else {
                match crate::java_name::decode(&entry.child) {
                    Some(java) if java.stale => entry.child.clone(),
                    _ => {
                        self.java_names.sequence += 1;
                        crate::java_name::stale_name(
                            &crate::java_name::java_units(&entry.child),
                            self.java_names.sequence,
                        )
                    }
                }
            };
            if name != entry.child {
                renames.insert(entry.child.clone(), name);
            }
        }
        let held: Vec<&str> = entries.iter().map(|entry| entry.child.as_str()).collect();
        let provider = self.provider();
        let segments = segments(root);
        let Some(parent) = self.node_at_segments(&segments, false)? else {
            return Ok(children.clone());
        };
        let present = present_child_names(provider, parent)?;
        let mut moved: Vec<(String, EditedNode)> = Vec::new();
        for name in present {
            let target = renames.get(&name);
            if target.is_none() && held.contains(&name.as_str()) {
                continue;
            }
            let node = detach_child(provider, parent, &name)?;
            if let (Some(target), Some(mut node)) = (target, node) {
                node.placed = true;
                moved.push((target.clone(), node));
            }
        }
        for (name, node) in moved {
            parent
                .children
                .insert(name, super::EditedChild::Present(Box::new(node)));
        }
        Ok(children.renamed(&|entry| {
            renames
                .get(&entry.child)
                .cloned()
                .unwrap_or_else(|| entry.child.clone())
        }))
    }

    /// `VersionEditor`'s `node.child(name)` along the added subtree at
    /// `root/source`, entering or adding empty nodes at `root/target`;
    /// whether it added any.
    fn mirror(&mut self, root: &str, source: &[String], target: &[String]) -> EditResult<bool> {
        let provider = self.provider();
        let mut target_segments = segments(root);
        target_segments.extend(target.iter().map(String::as_str));
        let mut added = self.node_at_segments(&target_segments, false)?.is_none();
        if added {
            self.node_at_segments(&target_segments, true)?;
        }
        let mut source_segments = segments(root);
        source_segments.extend(source.iter().map(String::as_str));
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
            added |= self.mirror(root, &from, &to)?;
        }
        Ok(added)
    }
}
