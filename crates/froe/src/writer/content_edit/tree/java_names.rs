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
use crate::segment::identifier::SegmentIdentifier;
use crate::writer::content_edit::model::ContentPath;
use crate::writer::content_edit::problem::EditResult;
use crate::writer::content_edit::users::{GROUPS_PATH, USERS_PATH};

use super::oak_map::{Children, tie_floor};
use super::{EditTree, EditedNode, detach_child, present_child_names};

/// The authorizable roots' children as Oak last wrote them in this
/// session, the sequence telling stale names apart, and what a tie
/// between entries of one hash and key asks of the commit's writer
/// ([`super::oak_map`]): its segments drawn after `floor` and in order,
/// and each tied root's children written in their storage order.
#[derive(Clone, Debug, Default)]
pub(crate) struct WrittenRoots {
    roots: BTreeMap<&'static str, Children>,
    sequence: u32,
    tied: bool,
    floor: Option<SegmentIdentifier>,
    write_orders: BTreeMap<&'static str, Vec<String>>,
    /// The roots whose commit write leaves two entries of one key in a
    /// leaf: the map as that write left it, which the commit's writer
    /// writes record for record (`EditTree::committed_maps`).
    committed: BTreeMap<&'static str, Children>,
}

/// What the commit's writer must keep for a tie: segments after `floor`
/// and in order, and the children of each path written in the order
/// given.
pub(crate) struct SegmentOrder {
    pub(crate) floor: Option<SegmentIdentifier>,
    pub(crate) write_orders: Vec<(ContentPath, Vec<String>)>,
}

/// Whether `entry` is a stored entry its key does not find — one of two
/// entries of one key, or one stored under another hash than its key's:
/// no overlay child stands for it, and the commit's writer keeps or drops
/// it as Oak's does (`crate::writer::oak_map_update`).
fn is_passenger(children: &Children, entry: &super::oak_map::Entry) -> bool {
    entry.record.is_some()
        && !crate::java_name::is_java_only(&entry.child)
        && !children.is_found(entry)
}

fn segments(root: &str) -> Vec<&str> {
    root[1..].split('/').collect()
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
            let written = if targets.is_empty() {
                written
            } else {
                let present = self.present_names(root)?.unwrap_or_default();
                let after = written.write(&targets, &present);
                let after = self.place(root, &after)?;
                self.java_names.roots.insert(root, after.clone());
                after
            };
            if tie_floor(&written).0 {
                self.java_names.committed.insert(root, written);
            }
        }
        Ok(())
    }

    /// The authorizable roots whose map the commit writes as Oak's writes
    /// of the session left it, record for record: one whose leaf holds two
    /// entries of one key. Oak's commit writes each root's map over the
    /// map its last flush wrote — a diff record over a leaf the flush
    /// merged, say — and a fresh map of the same entries would differ in
    /// which entry a later write keeps (`super::oak_map`).
    pub(super) fn committed_maps(&self) -> Vec<(ContentPath, Children)> {
        self.java_names
            .committed
            .iter()
            .map(|(root, children)| {
                (
                    ContentPath::parse(root)
                        .unwrap_or_else(|_| unreachable!("an authorizable root is a valid path")),
                    children.clone(),
                )
            })
            .collect()
    }

    /// What a tie asks of the commit's writer (`WrittenRoots`), if any
    /// write of the session left one.
    pub(crate) fn segment_order(&self) -> Option<SegmentOrder> {
        self.java_names.tied.then(|| SegmentOrder {
            floor: self.java_names.floor,
            write_orders: self
                .java_names
                .write_orders
                .iter()
                .map(|(root, order)| {
                    (
                        ContentPath::parse(root).unwrap_or_else(|_| {
                            unreachable!("an authorizable root is a valid path")
                        }),
                        order.clone(),
                    )
                })
                .collect(),
        })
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
        let after = before.write(keys, &present);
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
            if is_passenger(children, entry) {
                continue;
            }
            let name = if children.is_found(entry) {
                entry.name.clone()
            } else {
                // Stored under the hash of its key (rehashed beside a
                // namesake) or of the Java string it was written from.
                let units: Vec<u16> = if crate::hashing::map_entry_hash(&entry.name) == entry.hash {
                    entry.name.encode_utf16().collect()
                } else {
                    crate::java_name::java_units(&entry.child)
                };
                match crate::java_name::decode(&entry.child) {
                    Some(java) if java.stale && java.units == units => entry.child.clone(),
                    _ => {
                        self.java_names.sequence += 1;
                        crate::java_name::stale_name(&units, self.java_names.sequence)
                    }
                }
            };
            if name != entry.child {
                renames.insert(entry.child.clone(), name);
            }
        }
        let held: Vec<&str> = entries
            .iter()
            .filter(|entry| !is_passenger(children, entry))
            .map(|entry| entry.child.as_str())
            .collect();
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
        let placed = children.renamed(&|entry| {
            renames
                .get(&entry.child)
                .cloned()
                .unwrap_or_else(|| entry.child.clone())
        });
        let (tied, floor) = tie_floor(&placed);
        if tied {
            self.java_names.tied = true;
            if let Some(floor) = floor
                && self
                    .java_names
                    .floor
                    .is_none_or(|known| floor.oak_order(&known) == std::cmp::Ordering::Greater)
            {
                self.java_names.floor = Some(floor);
            }
        }
        if self.java_names.tied
            && let Some(root) = [USERS_PATH, GROUPS_PATH]
                .into_iter()
                .find(|known| *known == root)
        {
            self.java_names.write_orders.insert(
                root,
                placed
                    .entries()
                    .into_iter()
                    .map(|entry| entry.child)
                    .collect(),
            );
        }
        Ok(placed)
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
