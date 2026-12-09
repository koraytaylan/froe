//! `NodeTypeDefDiff` (`write-registration-and-blobs.md` §3.4): whether a
//! type's re-registration is `MAJOR` — which makes Oak re-validate the
//! whole repository — judged from the declared definitions of the type
//! node before and after.
//!
//! Only the verdict `MAJOR` matters (`NONE` and `TRIVIAL` are both
//! trivial), and with Oak's definition equality — every definition of one
//! declaring type equals every other — the per-group result of the child
//! definitions is the least of its candidates. Declared definitions are the
//! `jcr:propertyDefinition` and `jcr:childNodeDefinition` children in
//! same-name-sibling index order.

use std::collections::{BTreeMap, BTreeSet};

use super::memory::MemoryNode;

/// One declared property definition's attributes `PropDefDiff` reads.
struct PropertyDeclaration {
    mandatory: bool,
    multiple: bool,
    required_type: String,
    constraints: BTreeSet<String>,
}

/// One declared child definition's attributes `ChildNodeDefDiff` reads.
struct ChildDeclaration {
    mandatory: bool,
    same_name_siblings: bool,
    required_types: BTreeSet<String>,
}

/// The declared definitions named `prefix`, `prefix[2]`, … in index order.
fn declared<'node>(node: &'node MemoryNode, prefix: &str) -> Vec<&'node MemoryNode> {
    let mut indexed: Vec<(u64, &MemoryNode)> = node
        .children
        .iter()
        .filter_map(|(name, child)| {
            let index = if name == prefix {
                1
            } else {
                name.strip_prefix(prefix)?
                    .strip_prefix('[')?
                    .strip_suffix(']')?
                    .parse()
                    .ok()?
            };
            Some((index, child))
        })
        .collect();
    indexed.sort_by_key(|(index, _)| *index);
    indexed.into_iter().map(|(_, child)| child).collect()
}

/// A definition's key: its name, `*` when residual.
fn item_name(definition: &MemoryNode) -> String {
    definition.name("jcr:name").unwrap_or("*").to_owned()
}

fn string_set(node: &MemoryNode, name: &str) -> BTreeSet<String> {
    node.property(name)
        .map(|property| {
            property
                .values()
                .iter()
                .map(|value| match value {
                    crate::writer::content_edit::model::TypedValue::String(text)
                    | crate::writer::content_edit::model::TypedValue::Name(text) => text.clone(),
                    _ => String::new(),
                })
                .collect()
        })
        .unwrap_or_default()
}

fn properties(node: &MemoryNode) -> BTreeMap<String, PropertyDeclaration> {
    // A later declared definition with the same key replaces an earlier
    // one, as the diff's `HashMap.put` does.
    declared(node, "jcr:propertyDefinition")
        .into_iter()
        .map(|definition| {
            (
                item_name(definition),
                PropertyDeclaration {
                    mandatory: definition.boolean("jcr:mandatory"),
                    multiple: definition.boolean("jcr:multiple"),
                    required_type: definition
                        .string("jcr:requiredType")
                        .unwrap_or("UNDEFINED")
                        .to_owned(),
                    constraints: string_set(definition, "jcr:valueConstraints"),
                },
            )
        })
        .collect()
}

fn children(node: &MemoryNode) -> BTreeMap<String, Vec<ChildDeclaration>> {
    let mut groups: BTreeMap<String, Vec<ChildDeclaration>> = BTreeMap::new();
    for definition in declared(node, "jcr:childNodeDefinition") {
        let mut required_types = string_set(definition, "jcr:requiredPrimaryTypes");
        required_types.remove("nt:base");
        groups
            .entry(item_name(definition))
            .or_default()
            .push(ChildDeclaration {
                mandatory: definition.boolean("jcr:mandatory"),
                same_name_siblings: definition.boolean("jcr:sameNameSiblings"),
                required_types,
            });
    }
    groups
}

fn supertypes(node: &MemoryNode) -> BTreeSet<String> {
    let mut names: BTreeSet<String> = node.names("jcr:supertypes").into_iter().collect();
    names.remove("nt:base");
    names
}

/// `PropDefDiff` for a definition kept under one key.
fn property_is_major(before: &PropertyDeclaration, after: &PropertyDeclaration) -> bool {
    (!before.mandatory && after.mandatory)
        || (before.constraints != after.constraints
            && !after.constraints.is_empty()
            && (before.constraints.is_empty()
                || !after.constraints.is_superset(&before.constraints)))
        || (before.required_type != after.required_type && after.required_type != "UNDEFINED")
        || (before.multiple && !after.multiple)
}

/// `ChildNodeDefDiff` for an old and a new definition.
fn child_pair_is_major(before: &ChildDeclaration, after: &ChildDeclaration) -> bool {
    (!before.mandatory && after.mandatory)
        || (before.same_name_siblings && !after.same_name_siblings)
        || (before.required_types != after.required_types
            && !before.required_types.is_superset(&after.required_types))
}

/// Whether one group of child definitions is `MAJOR`: the least of its
/// candidate diffs — every old/new pair, removals when the new group is
/// smaller, additions when the old one is — is.
fn child_group_is_major(before: &[ChildDeclaration], after: &[ChildDeclaration]) -> bool {
    let pairs_major = before
        .iter()
        .all(|old| after.iter().all(|new| child_pair_is_major(old, new)));
    // A removal is always MAJOR; an addition is MAJOR when mandatory.
    let additions_major = after.len() <= before.len() || after.iter().all(|new| new.mandatory);
    pairs_major && additions_major
}

/// Whether changing the type node `before` into `after` is a `MAJOR`
/// change.
pub(super) fn is_major(before: &MemoryNode, after: &MemoryNode) -> bool {
    if supertypes(before) != supertypes(after)
        || before.boolean("jcr:isMixin") != after.boolean("jcr:isMixin")
        || (before.boolean("jcr:isAbstract") && !after.boolean("jcr:isAbstract"))
    {
        return true;
    }
    let (old_properties, new_properties) = (properties(before), properties(after));
    for (key, old) in &old_properties {
        match new_properties.get(key) {
            None => return true,
            Some(new) if property_is_major(old, new) => return true,
            Some(_) => {}
        }
    }
    if new_properties
        .iter()
        .any(|(key, new)| !old_properties.contains_key(key) && new.mandatory)
    {
        return true;
    }
    let (old_children, new_children) = (children(before), children(after));
    let empty = Vec::new();
    old_children.keys().chain(new_children.keys()).any(|key| {
        child_group_is_major(
            old_children.get(key).unwrap_or(&empty),
            new_children.get(key).unwrap_or(&empty),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::is_major;
    use crate::writer::content_edit::model::{NodeTypeTemplate, PropertyDefinitionTemplate};
    use crate::writer::content_edit::system::templates::write_type;

    fn type_with(properties: Vec<PropertyDefinitionTemplate>) -> super::MemoryNode {
        let mut template = NodeTypeTemplate::new("ex:t");
        template.properties = properties;
        write_type(None, &template, false).unwrap()
    }

    #[test]
    fn an_optional_addition_is_trivial_and_a_mandatory_one_major() {
        let before = type_with(vec![]);
        let optional = type_with(vec![PropertyDefinitionTemplate::new("ex:a")]);
        assert!(!is_major(&before, &optional));
        let mut mandatory = PropertyDefinitionTemplate::new("ex:a");
        mandatory.mandatory = true;
        assert!(is_major(&before, &type_with(vec![mandatory])));
        assert!(is_major(&optional, &before), "a removal is major");
    }

    #[test]
    fn constraints_types_and_arity_follow_prop_def_diff() {
        let base = PropertyDefinitionTemplate::new("ex:a");
        let before = type_with(vec![base.clone()]);
        let mut constrained = base.clone();
        constrained.value_constraints = Some(vec!["a".to_owned()]);
        assert!(is_major(&before, &type_with(vec![constrained.clone()])));
        assert!(!is_major(&type_with(vec![constrained]), &before));
        let mut undefined = base.clone();
        undefined.required_type = None;
        assert!(!is_major(&before, &type_with(vec![undefined])));
        let mut multiple = base;
        multiple.multiple = true;
        assert!(!is_major(&before, &type_with(vec![multiple.clone()])));
        assert!(is_major(&type_with(vec![multiple]), &before));
    }
}
