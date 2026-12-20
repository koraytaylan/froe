//! Resolve explicit order-before requests against the two snapshots. Follow
//! requested children through structural edits and report their final
//! placement relative to the original order.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use crate::content::{NodeState, PropertyValues, SegmentProvider};
use crate::error::Result;
use crate::writer::content_edit::{
    ContentPath, Operation, StagedBatch,
    snapshot::{names_of, node_at},
    system::content_root,
    tree::{CHILD_ORDER, ordered_children},
};

/// Final placement of a child explicitly reordered on an existing parent.
pub struct OrderChange {
    /// Parent path.
    pub path: Arc<str>,
    /// Visible child name.
    pub child: String,
    /// The following visible sibling, or None for the last child.
    pub before: Option<String>,
}

enum StructuralChange {
    Move { from: String, to: String },
    Created(String),
}

#[derive(Default)]
pub(super) struct Orders {
    targets: BTreeSet<String>,
    structural: Vec<StructuralChange>,
    pub(super) changes: Vec<OrderChange>,
}

impl Orders {
    pub(super) fn new(operations: &[Operation]) -> Self {
        let mut orders = Self::default();
        if operations
            .iter()
            .any(|op| matches!(op, Operation::OrderBefore { .. }))
        {
            for operation in operations {
                orders.request(operation);
            }
        }
        orders
    }

    fn request(&mut self, op: &Operation) {
        match op {
            Operation::OrderBefore { path, before }
                if path.name().is_some() && path.name() != before.as_deref() =>
            {
                self.targets.insert(path.as_str().to_owned());
            }
            Operation::Rename { path, name } => {
                if let Some(to) = path.parent().and_then(|parent| parent.child(name).ok()) {
                    self.relocate(path, &to);
                }
            }
            Operation::Move { from, to } => self.relocate(from, to),
            Operation::RemoveNode { path } => {
                self.targets.remove(path.as_str());
                self.take_target_descendants(path.as_str());
            }
            Operation::AddNode { path, .. } | Operation::Copy { to: path, .. } => {
                self.structural
                    .push(StructuralChange::Created(path.as_str().to_owned()));
            }
            _ => {}
        }
    }

    fn relocate(&mut self, from: &ContentPath, to: &ContentPath) {
        if from != to {
            let mut descendants = self.take_target_descendants(from.as_str());
            descendants.extend(self.targets.take(from.as_str()));
            self.targets.extend(
                descendants
                    .into_iter()
                    .map(|path| relocated_path(&path, from.as_str(), to.as_str())),
            );
            self.structural.push(StructuralChange::Move {
                from: from.as_str().to_owned(),
                to: to.as_str().to_owned(),
            });
        }
    }

    fn take_target_descendants(&mut self, path: &str) -> Vec<String> {
        let prefix = descendant_prefix(path);
        let names = descendant_names(self.targets.range(prefix.clone()..), path, &prefix);
        for name in &names {
            self.targets.remove(name);
        }
        names
    }

    pub(super) fn capture(
        &mut self,
        provider: &dyn SegmentProvider,
        staged: &StagedBatch,
    ) -> Result<()> {
        let Some(after) = staged.head_after else {
            return Ok(());
        };
        if self.targets.is_empty() {
            return Ok(());
        }

        let placements = self.placements(content_root(provider, after)?)?;
        let origins = self.origins(&placements);
        let original = content_root(provider, staged.head_before)?;
        for (parent, children) in placements {
            let Some(previous_parent) = origins.get(parent.as_str()) else {
                continue;
            };
            let previous_parent =
                ContentPath::parse(previous_parent).expect("validated parent path");
            let Some(node) = node_at(original, &previous_parent)? else {
                continue;
            };
            let visible = visible(node)?;
            self.capture_parent(&parent, &children, &previous_parent, &visible, &origins);
        }
        Ok(())
    }

    fn placements(&self, staged: NodeState<'_>) -> Result<BTreeMap<ContentPath, Vec<Placement>>> {
        let mut parents: BTreeMap<ContentPath, HashSet<String>> = BTreeMap::new();
        for target in &self.targets {
            let path = ContentPath::parse(target).expect("validated operation path");
            if let (Some(parent), Some(name)) = (path.parent(), path.name()) {
                parents.entry(parent).or_default().insert(name.to_owned());
            }
        }
        let mut placements = BTreeMap::new();
        for (parent, targets) in parents {
            let Some(node) = node_at(staged, &parent)? else {
                continue;
            };
            let current = visible(node)?;
            let children = current
                .iter()
                .enumerate()
                .filter(|(_, name)| targets.contains(*name))
                .map(|(position, name)| Placement {
                    child: parent.stored_child(name),
                    next: current
                        .get(position + 1)
                        .map(|next| parent.stored_child(next)),
                    position,
                })
                .collect();
            placements.insert(parent, children);
        }
        Ok(placements)
    }

    // Follow only the final parents, requested children and their successors
    // back through the operations. A path created during the batch has no
    // original identity, even if it reuses a name removed earlier.
    fn origins(
        &self,
        placements: &BTreeMap<ContentPath, Vec<Placement>>,
    ) -> HashMap<String, String> {
        let mut paths = BTreeMap::new();
        for (parent, children) in placements {
            for path in std::iter::once(parent).chain(
                children
                    .iter()
                    .flat_map(|child| std::iter::once(&child.child).chain(child.next.iter())),
            ) {
                paths.insert(path.as_str().to_owned(), path.as_str().to_owned());
            }
        }
        for change in self.structural.iter().rev() {
            match change {
                StructuralChange::Move { from, to } => move_subtree(&mut paths, to, from),
                StructuralChange::Created(path) => {
                    take_subtree(&mut paths, path);
                }
            }
        }
        paths
            .into_iter()
            .map(|(original, final_path)| (final_path, original))
            .collect()
    }

    fn capture_parent(
        &mut self,
        parent: &ContentPath,
        children: &[Placement],
        previous_parent: &ContentPath,
        previous: &[String],
        origins: &HashMap<String, String>,
    ) {
        let path: Arc<str> = Arc::from(parent.as_str());
        for child in children {
            if child.unchanged(previous_parent, previous, origins) {
                continue;
            }
            self.changes.push(OrderChange {
                path: Arc::clone(&path),
                child: child.child.name().expect("child path").to_owned(),
                before: child
                    .next
                    .as_ref()
                    .and_then(ContentPath::name)
                    .map(str::to_owned),
            });
        }
    }
}

struct Placement {
    child: ContentPath,
    next: Option<ContentPath>,
    position: usize,
}

impl Placement {
    fn unchanged(
        &self,
        previous_parent: &ContentPath,
        previous: &[String],
        origins: &HashMap<String, String>,
    ) -> bool {
        let Some(old_child) = previous.get(self.position) else {
            return false;
        };
        if origins.get(self.child.as_str()).map(String::as_str)
            != Some(previous_parent.stored_child(old_child).as_str())
        {
            return false;
        }
        match (previous.get(self.position + 1), &self.next) {
            (None, None) => true,
            (Some(previous), Some(next)) => {
                origins.get(next.as_str()).map(String::as_str)
                    == Some(previous_parent.stored_child(previous).as_str())
            }
            _ => false,
        }
    }
}

// A sorted path map lets structural changes visit only requests within their
// subtree, so independent renames and removals don't scan a wide parent.
// Descendants start at the slash boundary, beyond unrelated paths like /a-b.
fn descendant_prefix(path: &str) -> String {
    if path == "/" {
        path.to_owned()
    } else {
        format!("{path}/")
    }
}

fn descendant_names<'a>(
    names: impl Iterator<Item = &'a String>,
    path: &str,
    prefix: &str,
) -> Vec<String> {
    names
        .take_while(|name| name.starts_with(prefix))
        .filter(|name| name.as_str() != path)
        .cloned()
        .collect()
}

fn take_descendants<T>(paths: &mut BTreeMap<String, T>, path: &str) -> Vec<(String, T)> {
    let prefix = descendant_prefix(path);
    let names = descendant_names(
        paths.range(prefix.clone()..).map(|(name, _)| name),
        path,
        &prefix,
    );
    names
        .into_iter()
        .filter_map(|name| paths.remove_entry(&name))
        .collect()
}

fn take_subtree<T>(paths: &mut BTreeMap<String, T>, path: &str) -> Vec<(String, T)> {
    let exact = paths.remove_entry(path);
    let mut descendants = take_descendants(paths, path);
    descendants.extend(exact);
    descendants
}

fn move_subtree<T>(paths: &mut BTreeMap<String, T>, from: &str, to: &str) {
    for (path, value) in take_subtree(paths, from) {
        paths.insert(relocated_path(&path, from, to), value);
    }
}

fn relocated_path(path: &str, from: &str, to: &str) -> String {
    format!("{to}{}", &path[from.len()..])
}

// As in get, skip hidden and stale names, then append unlisted children
// in storage order. Read each side once regardless of the batch length.
fn visible(node: NodeState<'_>) -> Result<Vec<String>> {
    let mut names = Vec::new();
    for entry in node.children()? {
        let (name, _) = entry?;
        if !name.starts_with(':') {
            names.push(name);
        }
    }
    let property = node.property(CHILD_ORDER)?;
    let order = property
        .as_ref()
        .filter(|p| matches!(p.values, PropertyValues::Multiple(_)))
        .and_then(names_of)
        .unwrap_or_default();
    Ok(ordered_children(&order, names, String::as_str))
}
