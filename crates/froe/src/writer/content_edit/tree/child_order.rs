//! The order of a node's children inside a session, and the `:childOrder`
//! updates built from it (specification `write-session-semantics.md` §4).
//!
//! `AbstractTree.getChildNames()` is what every rebuilt `:childOrder`
//! comes from: with a `NAMES` `:childOrder`, the listed names still present
//! — each at most once — then the unlisted ones in the builder's order
//! (`OrderedChildnameIterator`); without one, the builder's order alone.
//! The builder's order is a stored node's canonical map order for the names
//! the session has not touched, then the touched ones in Java `HashMap`
//! order ([`SessionBuilder`]); a name is touched by any write at or below
//! it, so the order depends on the batch's exact call sequence, which the
//! operations replay into the model as Oak's session layer would.

use std::collections::HashSet;

use crate::content::property::PropertyType;
use crate::content::provider::SegmentProvider;
use crate::error::Result;
use crate::hashing::{compare_utf16_strings, map_entry_hash};
use crate::writer::content_edit::model::{ContentPath, TypedProperty, TypedValue};
use crate::writer::content_edit::problem::{EditError, EditProblem, EditResult};

use super::session_builder::SessionBuilder;
use super::{
    CHILD_ORDER, EditTree, EditedNode, NodeView, edited_property, names_property,
    present_child_names, set_property,
};

/// The names of a `:childOrder` property. Oak reads it as strict `NAMES`;
/// one stored as anything else is refused rather than guessed at.
fn listed_names(property: &TypedProperty, path: &ContentPath) -> EditResult<Vec<String>> {
    if !property.is_multiple() || property.property_type() != PropertyType::Name {
        return Err(EditError::rule(
            "R-child-order",
            path.as_str(),
            ":childOrder is not a multi-valued NAME property",
        ));
    }
    Ok(property
        .values()
        .iter()
        .map(|value| match value {
            TypedValue::Name(name) => name.clone(),
            _ => unreachable!("a NAME property holds NAME values"),
        })
        .collect())
}

/// The overlay node's `:childOrder`, when it has one.
pub(crate) fn child_order(
    provider: &dyn SegmentProvider,
    node: &EditedNode,
    path: &ContentPath,
) -> EditResult<Option<Vec<String>>> {
    match edited_property(provider, node, CHILD_ORDER)? {
        Some(order) => listed_names(&order, path).map(Some),
        None => Ok(None),
    }
}

fn set_child_order(
    provider: &dyn SegmentProvider,
    node: &mut EditedNode,
    names: Vec<String>,
) -> Result<()> {
    set_property(provider, node, CHILD_ORDER, Some(names_property(names)))?;
    Ok(())
}

/// `AbstractMutableTree.remove`'s parent update: a parent with
/// `:childOrder` is rewritten without the name, order otherwise kept.
pub(crate) fn remove_from_child_order(
    provider: &dyn SegmentProvider,
    session: &mut SessionBuilder,
    parent: &mut EditedNode,
    parent_path: &ContentPath,
    name: &str,
) -> EditResult<()> {
    if let Some(order) = child_order(provider, parent, parent_path)? {
        let order = order.into_iter().filter(|listed| listed != name).collect();
        session.update(parent_path);
        set_child_order(provider, parent, order)?;
    }
    Ok(())
}

/// `AbstractMutableTree.addChild`'s parent update: a parent with
/// `:childOrder` is rewritten with the name moved to the end.
pub(crate) fn append_to_child_order(
    provider: &dyn SegmentProvider,
    session: &mut SessionBuilder,
    parent: &mut EditedNode,
    parent_path: &ContentPath,
    name: &str,
) -> EditResult<()> {
    if let Some(order) = child_order(provider, parent, parent_path)? {
        let mut order: Vec<String> = order.into_iter().filter(|listed| listed != name).collect();
        order.push(name.to_owned());
        session.update(parent_path);
        set_child_order(provider, parent, order)?;
    }
    Ok(())
}

/// `MutableTree.addChild`'s parent update outside a session (a write
/// through a fresh `Root`): a parent with `:childOrder` gets the name
/// appended.
pub(crate) fn append_to_child_order_of_root_write(
    provider: &dyn SegmentProvider,
    parent: &mut EditedNode,
    parent_path: &ContentPath,
    name: &str,
) -> EditResult<()> {
    if let Some(order) = child_order(provider, parent, parent_path)? {
        let mut order: Vec<String> = order.into_iter().filter(|listed| listed != name).collect();
        order.push(name.to_owned());
        set_child_order(provider, parent, order)?;
    }
    Ok(())
}

/// `setOrderableChildren(true)` on a new node: an empty `:childOrder`
/// (`updateChildOrder(true)` over no children).
pub(crate) fn start_child_order(
    provider: &dyn SegmentProvider,
    session: &mut SessionBuilder,
    node: &mut EditedNode,
    path: &ContentPath,
) -> Result<()> {
    session.update(path);
    set_child_order(provider, node, Vec::new())
}

/// `OrderedChildnameIterator(order, all)`: the listed names present in
/// `all`, in list order and each once, then the rest of `all` in its
/// order.
pub(crate) fn ordered_child_names(order: &[String], all: Vec<String>) -> Vec<String> {
    let mut remaining: Vec<Option<String>> = all.into_iter().map(Some).collect();
    let mut names = Vec::with_capacity(remaining.len());
    for listed in order {
        if let Some(slot) = remaining
            .iter_mut()
            .find(|slot| slot.as_deref() == Some(listed.as_str()))
        {
            names.extend(slot.take());
        }
    }
    names.extend(remaining.into_iter().flatten());
    names
}

/// Sorts names into the order a written child map enumerates them in:
/// ascending unsigned `MapRecord.getHash`, then `String.compareTo`
/// (specification §4.2) — the order of any node the session has not
/// touched.
pub(crate) fn sort_in_base_order(names: &mut [String]) {
    names.sort_by(|first, second| {
        map_entry_hash(first)
            .cmp(&map_entry_hash(second))
            .then_with(|| compare_utf16_strings(first, second))
    });
}

impl EditTree<'_> {
    /// The names of the children of the node at `path`, hidden ones
    /// included, in no particular order.
    fn present_child_names_at(&self, path: &ContentPath) -> EditResult<Vec<String>> {
        match self.view(path)? {
            Some(NodeView::Edited(node)) => Ok(present_child_names(self.provider, node)?),
            Some(NodeView::Stored(node)) => Ok(node
                .child_node_entries()?
                .into_iter()
                .map(|(name, _)| name)
                .collect()),
            None => Err(EditError::refused(EditProblem::NodeNotFound {
                path: path.as_str().to_owned(),
            })),
        }
    }

    /// `getChildNodeNames()` of the session builder at `path`: the
    /// untouched names in base order, then the touched names that exist in
    /// Java `HashMap` order.
    pub(crate) fn builder_child_names(&self, path: &ContentPath) -> EditResult<Vec<String>> {
        let present = self.present_child_names_at(path)?;
        let touched = self.session.touched_names(path);
        let touched_set: HashSet<&str> = touched.iter().map(String::as_str).collect();
        let mut names: Vec<String> = present
            .iter()
            .filter(|name| !touched_set.contains(name.as_str()))
            .cloned()
            .collect();
        sort_in_base_order(&mut names);
        let present_set: HashSet<&str> = present.iter().map(String::as_str).collect();
        let existing_touched: Vec<String> = touched
            .iter()
            .filter(|name| present_set.contains(name.as_str()))
            .cloned()
            .collect();
        names.extend(existing_touched);
        Ok(names)
    }

    /// The `:childOrder` of the node at `path` as the batch has left it.
    pub(crate) fn child_order_at(&self, path: &ContentPath) -> EditResult<Option<Vec<String>>> {
        match self.property(path, CHILD_ORDER)? {
            Some(order) => listed_names(&order, path).map(Some),
            None => Ok(None),
        }
    }

    /// `AbstractTree.getChildNames()` of the node at `path`.
    pub(crate) fn child_names(&self, path: &ContentPath) -> EditResult<Vec<String>> {
        let builder = self.builder_child_names(path)?;
        Ok(match self.child_order_at(path)? {
            Some(order) => ordered_child_names(&order, builder),
            None => builder,
        })
    }

    /// `updateChildOrder(false)`: a node with `:childOrder` gets it
    /// rewritten from `getChildNames()`.
    pub(crate) fn rebuild_child_order(&mut self, path: &ContentPath) -> EditResult<()> {
        if self.child_order_at(path)?.is_none() {
            return Ok(());
        }
        let names = self.child_names(path)?;
        self.session.update(path);
        let provider = self.provider;
        let node = self.existing_node_mut(path)?;
        set_child_order(provider, node, names)?;
        Ok(())
    }

    /// `AbstractMutableTree.orderBefore`'s write: the parent's new
    /// `:childOrder`.
    pub(crate) fn write_child_order(
        &mut self,
        path: &ContentPath,
        names: Vec<String>,
    ) -> EditResult<()> {
        self.session.update(path);
        let provider = self.provider;
        let node = self.existing_node_mut(path)?;
        set_child_order(provider, node, names)?;
        Ok(())
    }
}
