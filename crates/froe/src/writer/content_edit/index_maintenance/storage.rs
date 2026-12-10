//! The storage strategies of the property family, as overlay edits
//! (specification §4.2–§4.4, IPS §2): the content mirror with its
//! pruning, the unique `entry` list, and the approximate counters drawn at
//! the strategies' own call sites.

use crate::content::property::PropertyType;
use crate::error::Result;
use crate::writer::content_edit::model::{ContentPath, TypedProperty, TypedValue};
use crate::writer::content_edit::problem::EditResult;
use crate::writer::content_edit::tree::internal::{has_children, property_names_of, remove_child};
use crate::writer::content_edit::tree::{EditTree, EditedNode, edited_property, set_property};
use crate::writer::index::approximate_counter::{
    COUNT_PROPERTY_PREFIX, adjust_once, counter_property_name,
};

/// One index entry: a key and the content path it points at.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct IndexEntry {
    /// The stored (encoded) key.
    pub key: String,
    /// The content path, or for a reference the property path.
    pub path: String,
}

impl IndexEntry {
    pub(crate) fn new(key: String, path: &str) -> Self {
        Self {
            key,
            path: path.to_owned(),
        }
    }
}

/// The `:count_*` values of `node`.
fn existing_counters(
    provider: &dyn crate::content::provider::SegmentProvider,
    node: &EditedNode,
) -> Result<Vec<i64>> {
    let mut existing = Vec::new();
    for name in property_names_of(provider, node)? {
        if !name.starts_with(COUNT_PROPERTY_PREFIX) {
            continue;
        }
        if let Some(property) = edited_property(provider, node, &name)?
            && let [TypedValue::Long(value)] = property.values()
        {
            existing.push(*value);
        }
    }
    Ok(existing)
}

/// The definition a storage node at `segments` belongs to: the path up to
/// its first hidden element.
fn definition_path(segments: &[&str]) -> ContentPath {
    let visible: Vec<&str> = segments
        .iter()
        .copied()
        .take_while(|segment| !segment.starts_with(':'))
        .collect();
    ContentPath::parse(&format!("/{}", visible.join("/"))).unwrap_or_else(|_| ContentPath::root())
}

fn with_storage<'a>(segments: &[&'a str], storage: &'a str) -> Vec<&'a str> {
    let mut all = segments.to_vec();
    all.push(storage);
    all
}

/// The path elements an entry's path is stored under.
fn elements(path: &str) -> Vec<&str> {
    path.split('/')
        .filter(|element| !element.is_empty())
        .collect()
}

/// `definition.child(storage)`: creates the storage node when missing.
pub(super) fn ensure(tree: &mut EditTree<'_>, definition: &[&str], storage: &str) -> Result<()> {
    tree.node_at_segments(&with_storage(definition, storage), true)?;
    Ok(())
}

fn node<'tree>(
    tree: &'tree mut EditTree<'_>,
    segments: &[&str],
    create: bool,
) -> Result<Option<&'tree mut EditedNode>> {
    tree.node_at_segments(segments, create)
}

/// `insert` of the mirror or unique strategy.
pub(super) fn insert(
    tree: &mut EditTree<'_>,
    definition: &[&str],
    storage: &str,
    key: &str,
    path: &str,
    unique: bool,
) -> EditResult<()> {
    let index = with_storage(definition, storage);
    adjust_at(tree, &index, true)?;
    let mut key_path = index.clone();
    key_path.push(key);
    if unique {
        let provider = tree.provider();
        let Some(key_node) = node(tree, &key_path, true)? else {
            return Ok(());
        };
        let mut entries = vec![path.to_owned()];
        if let Some(existing) = edited_property(provider, key_node, "entry")? {
            for value in existing.values() {
                if let TypedValue::String(value) = value
                    && value != path
                {
                    entries.push(value.clone());
                }
            }
        }
        set_entries(provider, key_node, entries)?;
        return Ok(());
    }
    adjust_at(tree, &key_path, true)?;
    let mut leaf = key_path;
    leaf.extend(elements(path));
    let provider = tree.provider();
    if let Some(leaf) = node(tree, &leaf, true)? {
        set_property(
            provider,
            leaf,
            "match",
            Some(TypedProperty::single(TypedValue::Boolean(true))),
        )?;
    }
    Ok(())
}

fn set_entries(
    provider: &dyn crate::content::provider::SegmentProvider,
    node: &mut EditedNode,
    entries: Vec<String>,
) -> Result<()> {
    let property = TypedProperty::multiple(
        PropertyType::String,
        entries.into_iter().map(TypedValue::String).collect(),
    )
    .unwrap_or_else(|_| unreachable!("every value is a STRING"));
    set_property(provider, node, "entry", Some(property))?;
    Ok(())
}

/// `ApproximateCounter.adjustCountSync(node, ±1)` on the node at
/// `segments`, drawn from the batch's counter generator through the tree's
/// session ([`SessionValues::with_counter_random`]).
///
/// [`SessionValues::with_counter_random`]: crate::writer::content_edit::session::values::SessionValues::with_counter_random
fn adjust_at(tree: &mut EditTree<'_>, segments: &[&str], added: bool) -> Result<()> {
    let provider = tree.provider();
    let Some(node) = tree.node_at_segments(segments, true)? else {
        return Ok(());
    };
    let existing = existing_counters(provider, node)?;
    let drawn =
        tree.session_values()
            .with_counter_random(&definition_path(segments), |random| {
                adjust_once(&existing, added, random)
                    .map(|value| (value, counter_property_name(random)))
            })?;
    if let Some((value, name)) = drawn
        && let Some(node) = tree.node_at_segments(segments, true)?
    {
        set_property(
            provider,
            node,
            &name,
            Some(TypedProperty::single(TypedValue::Long(value))),
        )?;
    }
    Ok(())
}

/// `remove` of the mirror or unique strategy, with the mirror's pruning.
pub(super) fn remove(
    tree: &mut EditTree<'_>,
    definition: &[&str],
    storage: &str,
    key: &str,
    path: &str,
    unique: bool,
) -> EditResult<()> {
    let index = with_storage(definition, storage);
    adjust_at(tree, &index, false)?;
    let mut key_path = index.clone();
    key_path.push(key);
    let provider = tree.provider();
    if unique {
        let Some(key_node) = node(tree, &key_path, false)? else {
            return Ok(());
        };
        let entries: Vec<String> = match edited_property(provider, key_node, "entry")? {
            Some(existing) => existing
                .values()
                .iter()
                .filter_map(|value| match value {
                    TypedValue::String(value) => Some(value.clone()),
                    _ => None,
                })
                .collect(),
            None => Vec::new(),
        };
        if entries.len() <= 1 {
            remove_at(tree, &key_path)?;
        } else {
            let remaining = entries.into_iter().filter(|entry| entry != path).collect();
            set_entries(provider, key_node, remaining)?;
        }
        return Ok(());
    }
    if node(tree, &key_path, false)?.is_none() {
        return Ok(());
    }
    adjust_at(tree, &key_path, false)?;
    let mut chain = vec![key_path.clone()];
    let mut current = key_path;
    for element in elements(path) {
        current.push(element);
        chain.push(current.clone());
    }
    let leaf_path = chain.last().cloned().unwrap_or_default();
    if let Some(leaf) = node(tree, &leaf_path, false)? {
        set_property(provider, leaf, "match", None)?;
    }
    // `prune`: from the leaf up to the key node, remove each node that
    // has neither `match` nor a child; stop at the first that has either.
    for segments in chain.iter().rev() {
        let Some(candidate) = node(tree, segments, false)? else {
            continue;
        };
        let matched = matches!(
            edited_property(provider, candidate, "match")?
                .as_ref()
                .map(TypedProperty::values),
            Some([TypedValue::Boolean(true)])
        );
        if matched || has_children(provider, candidate)? {
            return Ok(());
        }
        remove_at(tree, segments)?;
    }
    Ok(())
}

fn remove_at(tree: &mut EditTree<'_>, segments: &[&str]) -> Result<()> {
    let Some((name, parent)) = segments.split_last() else {
        return Ok(());
    };
    let provider = tree.provider();
    if let Some(parent) = node(tree, parent, false)? {
        remove_child(provider, parent, name)?;
    }
    Ok(())
}

/// The `entry` values of one unique key, in stored order; empty when the
/// key node is absent.
pub(super) fn unique_entries(
    tree: &mut EditTree<'_>,
    definition: &[&str],
    storage: &str,
    key: &str,
) -> Result<Vec<String>> {
    Ok(unique_key_entries(tree, definition, storage, key)?.unwrap_or_default())
}

/// The `entry` values of one unique key, in stored order; `None` when the
/// key node is absent, empty when it has no `entry`.
pub(super) fn unique_key_entries(
    tree: &mut EditTree<'_>,
    definition: &[&str],
    storage: &str,
    key: &str,
) -> Result<Option<Vec<String>>> {
    let mut key_path = with_storage(definition, storage);
    key_path.push(key);
    let provider = tree.provider();
    let Some(key_node) = node(tree, &key_path, false)? else {
        return Ok(None);
    };
    Ok(Some(
        edited_property(provider, key_node, "entry")?
            .map(|entries| {
                entries
                    .values()
                    .iter()
                    .map(|value| match value {
                        TypedValue::String(text) => text.clone(),
                        other => format!("{other:?}"),
                    })
                    .collect()
            })
            .unwrap_or_default(),
    ))
}
