//! Resolve explicit order-before requests against the two snapshots. Keep
//! only the final placement of each requested child, in final sibling order.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::content::{NodeState, PropertyState, PropertyValues};
use crate::error::Result;
use crate::writer::content_edit::{
    ContentPath, Operation, snapshot::names_of, tree::ordered_children,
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

#[derive(Default)]
pub(super) struct Orders {
    targets: HashMap<ContentPath, HashSet<String>>,
    pub(super) changes: Vec<OrderChange>,
}

impl Orders {
    pub(super) fn request(&mut self, op: &Operation) {
        if let Operation::OrderBefore { path, before } = op
            && let (Some(parent), Some(name)) = (path.parent(), path.name())
            && before.as_deref() != Some(name)
        {
            self.targets
                .entry(parent)
                .or_default()
                .insert(name.to_owned());
        }
    }

    pub(super) fn capture(
        &mut self,
        parent: &ContentPath,
        original: NodeState<'_>,
        staged: NodeState<'_>,
        old: Option<&PropertyState>,
        new: Option<&PropertyState>,
    ) -> Result<()> {
        let Some(targets) = self.targets.get(parent) else {
            return Ok(());
        };
        let previous = visible(original, old)?;
        let current = visible(staged, new)?;
        let positions: HashMap<_, _> = previous
            .iter()
            .enumerate()
            .filter(|(_, name)| targets.contains(*name))
            .map(|(i, name)| (name, i))
            .collect();
        let path: Arc<str> = Arc::from(parent.as_str());
        for (i, child) in current.iter().enumerate() {
            if !targets.contains(child) {
                continue;
            }
            let next = current.get(i + 1);
            if positions.get(child) == Some(&i) && previous.get(i + 1) == next {
                continue;
            }
            self.changes.push(OrderChange {
                path: Arc::clone(&path),
                child: child.clone(),
                before: next.cloned(),
            });
        }
        Ok(())
    }
}

// As in get, skip hidden and stale names, then append unlisted children
// in storage order. Read each side once regardless of the batch length.
fn visible(node: NodeState<'_>, property: Option<&PropertyState>) -> Result<Vec<String>> {
    let mut names = Vec::new();
    for entry in node.children()? {
        let (name, _) = entry?;
        if !name.starts_with(':') {
            names.push(name);
        }
    }
    let order = property
        .filter(|p| matches!(p.values, PropertyValues::Multiple(_)))
        .and_then(names_of)
        .unwrap_or_default();
    Ok(ordered_children(&order, names, String::as_str))
}
