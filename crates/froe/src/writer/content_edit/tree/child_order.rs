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

use std::borrow::Cow;
use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};

use crate::content::property::PropertyType;
use crate::content::provider::SegmentProvider;
use crate::error::Result;
use crate::hashing::{compare_utf16_strings, map_entry_hash};
use crate::writer::content_edit::model::{BinarySource, ContentPath, TypedProperty, TypedValue};
use crate::writer::content_edit::problem::{EditError, EditProblem, EditResult};

use super::order_sequence::OrderSequence;
use super::session_builder::SessionBuilder;
use super::{
    CHILD_ORDER, EditTree, EditedNode, NodeView, edited_property, present_child_names, set_property,
};

/// A multi-valued NAME property.
pub(crate) fn names_property(names: Vec<String>) -> TypedProperty {
    TypedProperty::multiple(
        PropertyType::Name,
        names.into_iter().map(TypedValue::Name).collect(),
    )
    .unwrap_or_else(|_| unreachable!("every value is a NAME"))
}

/// The names of a `:childOrder` as `NodeState.getNames` and
/// `AbstractTree.getChildNames` read it: a `NAMES` property's values;
/// any other type lists nothing — the node still has orderable children
/// (`hasOrderableChildren` asks only whether the property exists), so its
/// child order is the builder's.
pub(super) fn listed_names(property: &TypedProperty) -> impl Iterator<Item = &str> {
    let values = if property.is_multiple() && property.property_type() == PropertyType::Name {
        property.values()
    } else {
        &[]
    };
    values.iter().filter_map(|value| match value {
        TypedValue::Name(name) => Some(name.as_str()),
        _ => None,
    })
}

/// The names of a `:childOrder` as `AbstractMutableTree.addChild` and
/// `remove` read it: `order.getValue(NAMES)`, which converts any type —
/// each value's string form, a single value as a one-element list.
fn converted_names(
    provider: &dyn SegmentProvider,
    property: &TypedProperty,
    path: &ContentPath,
    files: &super::BinaryFiles,
) -> EditResult<Vec<String>> {
    property
        .values()
        .iter()
        .map(|value| value_text(provider, value, path, files))
        .collect()
}

/// `Conversions.convert(value).toString()`.
fn value_text(
    provider: &dyn SegmentProvider,
    value: &TypedValue,
    path: &ContentPath,
    files: &super::BinaryFiles,
) -> EditResult<String> {
    Ok(match value {
        TypedValue::String(text)
        | TypedValue::Date(text)
        | TypedValue::Name(text)
        | TypedValue::Path(text)
        | TypedValue::Reference(text)
        | TypedValue::WeakReference(text)
        | TypedValue::Uri(text)
        | TypedValue::Decimal(text) => text.clone(),
        TypedValue::Long(number) => number.to_string(),
        TypedValue::Double(number) => crate::content::property::double_to_text(*number),
        TypedValue::Boolean(truth) => truth.to_string(),
        TypedValue::Binary(source) => {
            let bytes = match source {
                BinarySource::Inline(bytes) => bytes.clone(),
                BinarySource::Preserved { record, .. } => {
                    match crate::content::value::read_binary_value(provider, *record)? {
                        crate::content::value::BinaryValue::External { blob_identifier } => {
                            external(&blob_identifier, path)?
                        }
                        crate::content::value::BinaryValue::Inline { .. } => {
                            crate::content::value::read_binary_content(provider, *record)?
                        }
                    }
                }
                BinarySource::External { identifier } => external(identifier, path)?,
                BinarySource::File(file) => files.read(file)?,
            };
            String::from_utf8_lossy(&bytes).into_owned()
        }
    })
}

/// The content of an external binary `:childOrder` value: an in-memory id
/// carries it; anything else is in a blob store this reader is not given.
fn external(identifier: &str, path: &ContentPath) -> EditResult<Vec<u8>> {
    super::external_content(None, identifier).map_err(|problem| {
        let details = match problem {
            super::ExternalBlobProblem::NoDataStore(details)
            | super::ExternalBlobProblem::NotFound(details)
            | super::ExternalBlobProblem::Unreadable(details) => details,
        };
        EditError::rule("R-external-blob-store", path.as_str(), details)
    })
}

/// The overlay node's `:childOrder` as `addChild` and `remove` read it,
/// when it has one.
pub(crate) fn child_order(
    provider: &dyn SegmentProvider,
    node: &EditedNode,
    path: &ContentPath,
    files: &super::BinaryFiles,
) -> EditResult<Option<Vec<String>>> {
    match edited_property(provider, node, CHILD_ORDER)? {
        Some(order) => converted_names(provider, &order, path, files).map(Some),
        None => Ok(None),
    }
}

pub(super) fn set_child_order(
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
    if ChildOrderIndex::try_remove(parent, name) {
        session.update(parent_path);
    } else if let Some(order) = child_order(provider, parent, parent_path, &session.binary_files)? {
        let order = order.into_iter().filter(|listed| listed != name).collect();
        session.update(parent_path);
        set_child_order(provider, parent, order)?;
    }
    Ok(())
}

/// Per-parent index for the pending NAMES property. Only a list with
/// repeated names needs the literal Oak loop for `orderBefore`.
#[derive(Clone, Debug)]
pub(crate) enum ChildOrderIndex {
    Distinct(OrderSequence),
    Repeated(RepeatedOrder),
}

/// Live names in a repeated NAMES order. `AbstractMutableTree.remove` drops every
/// occurrence of a name, so consecutive removals can update just the
/// counts and filter the vector once when the order is read or written.
/// Even an unchanged order is indexed after a write: all the removed
/// children could be unlisted (`write-content-edits.md` §5.4).
#[derive(Clone, Debug)]
pub(crate) struct RepeatedOrder {
    occurrences: HashMap<String, usize>,
    live_len: usize,
    base_len: Option<usize>,
}

impl ChildOrderIndex {
    pub(super) fn for_parent(
        parent: &EditedNode,
        base: Option<&TypedProperty>,
    ) -> Option<Box<Self>> {
        let order = parent
            .properties
            .get(CHILD_ORDER)
            .map_or(base, Option::as_ref)?;
        if !order.is_multiple() || order.property_type() != PropertyType::Name {
            return None;
        }
        // A new orderable leaf has nothing to index. Keep the index when
        // a stored list was emptied: each later unlisted removal would
        // otherwise reread that list to compare against the base.
        if order.values().is_empty() && base.is_none() {
            return None;
        }
        if let Some(sequence) = OrderSequence::new(order, base) {
            return Some(Box::new(Self::Distinct(sequence)));
        }
        let mut occurrences = HashMap::new();
        for name in listed_names(order) {
            *occurrences.entry(name.to_owned()).or_default() += 1;
        }
        Some(Box::new(Self::Repeated(RepeatedOrder {
            occurrences,
            live_len: order.values().len(),
            base_len: base.map(|property| property.values().len()),
        })))
    }

    /// Keep the overlay entry exactly while there is a difference. Its
    /// value is supplied by `effective_property` at read and write time.
    fn record_change(parent: &mut EditedNode, matches_base: bool) {
        if matches_base {
            parent.properties.remove(CHILD_ORDER);
        } else if !parent.properties.contains_key(CHILD_ORDER) {
            parent
                .properties
                .insert(CHILD_ORDER.to_owned(), Some(names_property(Vec::new())));
        }
    }

    /// Repeated names use the original list and a count per name. The
    /// first change to a stored list needs an overlay entry and a change
    /// back to the base length needs a full comparison to clear it.
    fn try_remove(parent: &mut EditedNode, name: &str) -> bool {
        let index = match parent.child_order_index.as_deref_mut() {
            None => return false,
            Some(Self::Distinct(sequence)) => {
                sequence.remove(name);
                let matches_base = sequence.matches_base();
                Self::record_change(parent, matches_base);
                return true;
            }
            Some(Self::Repeated(index)) => index,
        };
        let Some(count) = index.occurrences.get_mut(name) else {
            return true;
        };
        let remaining = index.live_len - *count;
        if !parent.properties.contains_key(CHILD_ORDER) || index.base_len == Some(remaining) {
            return false;
        }
        // Keep the key: appending the same name must discard its old slots.
        *count = 0;
        index.live_len = remaining;
        true
    }

    /// In a list with duplicates, an append of an existing name must
    /// drop every old occurrence, as in `AbstractMutableTree.addChild`.
    fn try_append(parent: &mut EditedNode, name: &str) -> bool {
        let index = match parent.child_order_index.as_deref_mut() {
            None => return false,
            Some(Self::Distinct(sequence)) => {
                sequence.move_before(name, None);
                let matches_base = sequence.matches_base();
                Self::record_change(parent, matches_base);
                return true;
            }
            Some(Self::Repeated(index)) => index,
        };
        let Some(Some(order)) = parent.properties.get_mut(CHILD_ORDER) else {
            return false;
        };
        if index.base_len == Some(index.live_len + 1) {
            return false;
        }
        let Entry::Vacant(entry) = index.occurrences.entry(name.to_owned()) else {
            return false;
        };
        entry.insert(1);
        index.live_len += 1;
        order.push_name(name.to_owned());
        true
    }
}

impl EditedNode {
    /// A same-parent move leaves just one unlisted child in a previously
    /// complete order. The builder therefore puts it after all survivors.
    pub(super) fn move_in_complete_order(&mut self, old_name: &str, new_name: &str) {
        if let Some(ChildOrderIndex::Distinct(sequence)) = self.child_order_index.as_deref_mut() {
            sequence.remove(old_name);
            sequence.move_before(new_name, None);
            let matches_base = sequence.matches_base();
            ChildOrderIndex::record_change(self, matches_base);
            self.children.order_complete = true;
        }
    }

    /// A null target uses `getChildNames()`, which equals the listed order
    /// after a complete rebuild until the child set changes (§4.1).
    pub(super) fn try_reorder(&mut self, name: &str, before: Option<&str>) -> bool {
        let Some(ChildOrderIndex::Distinct(sequence)) = self.child_order_index.as_deref_mut()
        else {
            return false;
        };
        if before.is_none() && !self.children.order_complete {
            return false;
        }
        if !sequence.move_before(name, before) {
            return false;
        }
        let matches_base = sequence.matches_base();
        ChildOrderIndex::record_change(self, matches_base);
        true
    }

    /// Applies pending child-order edits both to in-session reads and
    /// to the values passed to the record writer.
    pub(super) fn effective_property<'a>(
        &self,
        name: &str,
        property: &'a TypedProperty,
    ) -> Cow<'a, TypedProperty> {
        if name == CHILD_ORDER {
            match self.child_order_index.as_deref() {
                Some(ChildOrderIndex::Distinct(sequence)) => {
                    return Cow::Owned(names_property(sequence.names()));
                }
                Some(ChildOrderIndex::Repeated(index))
                    if index.live_len != property.values().len() =>
                {
                    let names = listed_names(property)
                        .filter(|listed| index.occurrences.get(*listed) != Some(&0))
                        .map(str::to_owned)
                        .collect();
                    return Cow::Owned(names_property(names));
                }
                _ => {}
            }
        }
        Cow::Borrowed(property)
    }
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
    if ChildOrderIndex::try_append(parent, name) {
        session.update(parent_path);
    } else if let Some(order) = child_order(provider, parent, parent_path, &session.binary_files)? {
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
    if ChildOrderIndex::try_append(parent, name) {
        return Ok(());
    }
    if let Some(order) = child_order(
        provider,
        parent,
        parent_path,
        &super::BinaryFiles::default(),
    )? {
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
    ordered_children(order, all, String::as_str)
}

/// Reorder entries along with their names, without looking up each child again.
pub(crate) fn ordered_children<T>(
    order: &[String],
    all: Vec<T>,
    name: impl Fn(&T) -> &str,
) -> Vec<T> {
    if order.is_empty() || all.len() < 2 {
        return all;
    }
    let mut head: HashMap<&str, usize> = HashMap::with_capacity(all.len());
    let mut next = vec![usize::MAX; all.len()];
    for (index, entry) in all.iter().enumerate().rev() {
        if let Some(previous) = head.insert(name(entry), index) {
            next[index] = previous;
        }
    }
    let mut picked = Vec::with_capacity(all.len().min(order.len()));
    for listed in order {
        if let Some(slot) = head.get_mut(listed.as_str()) {
            let index = *slot;
            if index != usize::MAX {
                picked.push(index);
                *slot = next[index];
            }
        }
    }
    let mut remaining: Vec<Option<T>> = all.into_iter().map(Some).collect();
    let mut names = Vec::with_capacity(remaining.len());
    for index in picked {
        names.extend(remaining[index].take());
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

    /// The `:childOrder` of the node at `path` as the batch has left it,
    /// read as `getNames` reads it (a property of another type lists
    /// nothing); `None` without one.
    pub(crate) fn child_order_at(&self, path: &ContentPath) -> EditResult<Option<Vec<String>>> {
        Ok(self
            .property(path, CHILD_ORDER)?
            .map(|order| listed_names(&order).map(str::to_owned).collect()))
    }

    /// `AbstractTree.getChildNames()` of the node at `path`.
    pub(crate) fn child_names(&self, path: &ContentPath) -> EditResult<Vec<String>> {
        let builder = self.builder_child_names(path)?;
        Ok(match self.child_order_at(path)? {
            Some(order) => ordered_child_names(&order, builder),
            None => builder,
        })
    }

    /// `parent.getNodes()` skips hidden children. Until a rebuild has
    /// established completeness, unlisted names may follow the listed ones.
    pub(super) fn next_visible_sibling(
        &self,
        parent: &ContentPath,
        name: &str,
    ) -> EditResult<Option<String>> {
        if name.starts_with(':') {
            return Ok(None);
        }
        if let Some(NodeView::Edited(node)) = self.view(parent)?
            && node.children.order_complete
            && let Some(ChildOrderIndex::Distinct(sequence)) = node.child_order_index.as_deref()
        {
            return Ok(sequence.next_visible(name).map(str::to_owned));
        }
        let mut names = self.child_names(parent)?.into_iter();
        names.find(|child| child == name);
        Ok(names.find(|child| !child.starts_with(':')))
    }

    /// `updateChildOrder(false)`: a node with `:childOrder` gets it
    /// rewritten from `getChildNames()`.
    pub(crate) fn rebuild_child_order(&mut self, path: &ContentPath) -> EditResult<()> {
        // A same-parent move updates this property twice. Even when
        // the order is already complete, both writes count for flushes.
        if self.existing_node_mut(path)?.children.order_complete {
            self.session.update(path);
            return Ok(());
        }
        let Some(order) = self.child_order_at(path)? else {
            return Ok(());
        };
        let names = ordered_child_names(&order, self.builder_child_names(path)?);
        self.session.update(path);
        let provider = self.provider;
        let node = self.existing_node_mut(path)?;
        set_child_order(provider, node, names)?;
        node.children.order_complete = true;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::ordered_child_names;

    #[test]
    fn ordered_child_names_preserves_duplicates_and_unlisted_order() {
        let all = vec![
            "a".to_owned(),
            "b".to_owned(),
            "a".to_owned(),
            "c".to_owned(),
        ];
        let order = vec![
            "a".to_owned(),
            "missing".to_owned(),
            "c".to_owned(),
            "a".to_owned(),
            "a".to_owned(),
        ];
        assert_eq!(ordered_child_names(&order, all), ["a", "c", "a", "b"]);

        let empty_order: Vec<String> = Vec::new();
        assert_eq!(
            ordered_child_names(&empty_order, vec!["x".to_owned(), "y".to_owned()]),
            ["x", "y"]
        );
        assert_eq!(
            ordered_child_names(&order, Vec::new()),
            Vec::<String>::new()
        );
    }

    #[test]
    fn ordered_child_names_handles_wide_node_in_linear_time() {
        let all: Vec<String> = (0..20_000).map(|i| format!("n{i:05}")).collect();
        let mut order: Vec<String> = (0..20_000)
            .step_by(2)
            .rev()
            .map(|i| format!("n{i:05}"))
            .collect();
        order.push("n00000".to_owned());
        order.push("missing".to_owned());

        let mut expected: Vec<String> = (0..20_000)
            .step_by(2)
            .rev()
            .map(|i| format!("n{i:05}"))
            .collect();
        expected.extend((1..20_000).step_by(2).map(|i| format!("n{i:05}")));

        let start = Instant::now();
        let actual = ordered_child_names(&order, all);
        let elapsed = start.elapsed();

        assert_eq!(actual, expected);
        assert!(
            elapsed.as_secs_f64() < 2.0,
            "20_000-entry ordered_child_names took too long: {elapsed:?}"
        );
    }
}
