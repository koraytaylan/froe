//! Privilege registration (`write-registration-and-blobs.md` §4):
//! `PrivilegeManagerImpl.registerPrivilege` and `PrivilegeDefinitionWriter`,
//! `PrivilegeValidator`'s checks, and `JcrAllCommitHook`'s update of
//! `jcr:all`.
//!
//! Privilege bits are `PrivilegeBits`: one `long` while it fits below
//! `Long.MAX_VALUE / 2`, an array of longs beyond. A new non-aggregate
//! privilege takes `rep:next` and advances it — a long shifts left; an
//! array whose last element is at or above the limit becomes one element
//! longer with only its last element, `1`, set.

use std::collections::BTreeMap;

use crate::content::property::PropertyType;
use crate::writer::content_edit::model::{TypedProperty, TypedValue};
use crate::writer::content_edit::problem::{EditError, EditResult};

use super::memory::{MemoryNode, multiple};

/// The path of the privilege store.
pub(super) const PRIVILEGES_PATH: &str = "/jcr:system/rep:privileges";

/// `PrivilegeBits.NEXT_AFTER_BUILT_INS`.
const NEXT_AFTER_BUILT_INS: i64 = 1 << 21;

/// `NamespaceConstants.RESERVED_PREFIXES`.
const RESERVED_PREFIXES: [&str; 8] = ["xml", "jcr", "nt", "mix", "xmlns", "rep", "sv", "oak"];

/// `PrivilegeBits`: the longs, a single one being the simple form.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) struct PrivilegeBits(Vec<i64>);

impl PrivilegeBits {
    /// `PrivilegeBits.getInstance(property)`: empty when absent.
    pub(super) fn of(node: &MemoryNode, name: &str) -> EditResult<Self> {
        let Some(property) = node.property(name) else {
            return Ok(Self(Vec::new()));
        };
        let mut longs = Vec::new();
        for value in property.values() {
            match value {
                TypedValue::Long(long) if *long >= 0 => longs.push(*long),
                _ => {
                    return Err(EditError::rule(
                        "R-privilege-bits",
                        PRIVILEGES_PATH,
                        format!("{name} holds a value PrivilegeBits does not accept"),
                    ));
                }
            }
        }
        Ok(Self(longs))
    }

    pub(super) fn is_empty(&self) -> bool {
        self.0.iter().all(|long| *long == 0)
    }

    /// `nextBits()`.
    pub(super) fn next(&self) -> Self {
        let limit = i64::MAX / 2;
        match self.0.split_last() {
            None => Self(vec![NEXT_AFTER_BUILT_INS]),
            Some((last, earlier)) if *last < limit => {
                let mut longs = earlier.to_vec();
                longs.push(last << 1);
                Self(longs)
            }
            Some(_) => {
                let mut longs = vec![0; self.0.len() + 1];
                if let Some(last) = longs.last_mut() {
                    *last = 1;
                }
                Self(longs)
            }
        }
    }

    /// `add(other)`: element-wise OR, the longer length kept.
    pub(super) fn or(&self, other: &Self) -> Self {
        let length = self.0.len().max(other.0.len());
        Self(
            (0..length)
                .map(|index| {
                    self.0.get(index).copied().unwrap_or(0)
                        | other.0.get(index).copied().unwrap_or(0)
                })
                .collect(),
        )
    }

    /// `includes(other)`: every bit of `other` is set here.
    fn includes(&self, other: &Self) -> bool {
        other.0.iter().enumerate().all(|(index, long)| {
            let mine = self.0.get(index).copied().unwrap_or(0);
            mine & long == *long
        })
    }

    /// `asPropertyState`: always `LONGS`.
    pub(super) fn to_property(&self) -> TypedProperty {
        multiple(
            PropertyType::Long,
            self.0.iter().copied().map(TypedValue::Long).collect(),
        )
    }
}

fn failure(rule: &'static str, details: impl std::fmt::Display) -> EditError {
    EditError::rule(rule, PRIVILEGES_PATH, details.to_string())
}

/// The arguments of `registerPrivilege`, names already mapped to Oak
/// names.
pub(super) struct Registration<'request> {
    pub(super) name: &'request str,
    pub(super) is_abstract: bool,
    /// The declared aggregates, duplicates removed, first occurrence kept.
    pub(super) aggregates: Vec<String>,
}

/// `PrivilegeDefinitionWriter.writeDefinitions` for one definition over the
/// privilege store `privileges`: the new child and `rep:next`.
pub(super) fn register(
    privileges: &mut MemoryNode,
    registration: &Registration<'_>,
) -> EditResult<()> {
    let name = registration.name;
    if privileges.children.contains_key(name) {
        return Err(failure(
            "PrivilegeManager",
            format!("RepositoryException: Privilege definition with name '{name}' already exists."),
        ));
    }
    let mut next = PrivilegeBits::of(privileges, "rep:next")?;
    if next.0.is_empty() {
        next = PrivilegeBits(vec![NEXT_AFTER_BUILT_INS]);
    }
    let mut definition = MemoryNode::typed("rep:Privilege");
    if registration.is_abstract {
        definition.set_boolean("rep:isAbstract", true);
    }
    if !registration.aggregates.is_empty() {
        definition.set_names("rep:aggregates", registration.aggregates.clone());
    }
    let bits = if let Some(bits) = built_in_bits(name) {
        bits
    } else if registration.aggregates.is_empty() {
        let bits = next.clone();
        next = next.next();
        bits
    } else {
        let mut bits = PrivilegeBits(Vec::new());
        for aggregate in &registration.aggregates {
            bits = bits.or(&bits_of(privileges, aggregate)?);
        }
        if bits.is_empty() {
            return Err(failure(
                "PrivilegeManager",
                format!(
                    "RepositoryException: Illegal aggregation of non-exising privileges on \
                     '{name}'."
                ),
            ));
        }
        bits
    };
    definition.set("rep:bits", bits.to_property());
    privileges.children.insert(name.to_owned(), definition);
    privileges.set("rep:next", next.to_property());
    if let Some(order) = privileges.property(":childOrder").cloned() {
        let mut names: Vec<String> = order.values().iter().filter_map(name_of).collect();
        if !names.iter().any(|existing| existing == name) {
            names.push(name.to_owned());
        }
        privileges.set_names(":childOrder", names);
    }
    Ok(())
}

fn name_of(value: &TypedValue) -> Option<String> {
    match value {
        TypedValue::Name(text) | TypedValue::String(text) => Some(text.clone()),
        _ => None,
    }
}

/// `PrivilegeBits.BUILT_IN`: the bits of the non-aggregate built-in
/// privileges, in `PrivilegeBits`' order of allocation.
fn built_in_bits(name: &str) -> Option<PrivilegeBits> {
    const BUILT_IN: [&str; 21] = [
        "rep:readNodes",
        "rep:readProperties",
        "rep:addProperties",
        "rep:alterProperties",
        "rep:removeProperties",
        "jcr:addChildNodes",
        "jcr:removeChildNodes",
        "jcr:removeNode",
        "jcr:readAccessControl",
        "jcr:modifyAccessControl",
        "jcr:nodeTypeManagement",
        "jcr:versionManagement",
        "jcr:lockManagement",
        "jcr:lifecycleManagement",
        "jcr:retentionManagement",
        "jcr:workspaceManagement",
        "jcr:nodeTypeDefinitionManagement",
        "jcr:namespaceManagement",
        "rep:privilegeManagement",
        "rep:userManagement",
        "rep:indexDefinitionManagement",
    ];
    BUILT_IN
        .iter()
        .position(|built_in| *built_in == name)
        .map(|position| PrivilegeBits(vec![1 << position]))
}

/// `PrivilegeBitsProvider.getBits(name)`: the stored `rep:bits` — which
/// for a built-in privilege are its `BUILT_IN` bits in any store Oak
/// initialized — else the built-in bits, else none (an unknown name is
/// ignored).
fn bits_of(privileges: &MemoryNode, name: &str) -> EditResult<PrivilegeBits> {
    match privileges.children.get(name) {
        Some(definition) => PrivilegeBits::of(definition, "rep:bits"),
        None => Ok(built_in_bits(name).unwrap_or(PrivilegeBits(Vec::new()))),
    }
}

/// A stored definition's declared aggregates.
fn declared(definition: &MemoryNode) -> Vec<String> {
    definition.names("rep:aggregates")
}

/// `PrivilegeValidator.childNodeAdded` for the definition `name` added to
/// the store `before` became `after`, then the `rep:next` change.
pub(super) fn validate(before: &MemoryNode, after: &MemoryNode, name: &str) -> EditResult<()> {
    let prefix = name.split_once(':').map_or("", |(prefix, _)| prefix);
    if RESERVED_PREFIXES.contains(&prefix) {
        return Err(failure(
            "PRIV-1",
            format!(
                "Privilege 1: Failed to register custom privilege: Definition uses reserved \
                 namespace: {name}"
            ),
        ));
    }
    let definition = &after.children[name];
    let bits = PrivilegeBits::of(definition, "rep:bits")?;
    if bits.is_empty() {
        return Err(failure(
            "PRIV-48",
            "CONSTRAINT 48: PrivilegeBits are missing.",
        ));
    }
    let declared_names = declared(definition);
    if declared_names.is_empty() {
        for existing in before.children.values() {
            let existing_bits = PrivilegeBits::of(existing, "rep:bits")?;
            if !existing_bits.is_empty() && bits.includes(&existing_bits) {
                return Err(failure(
                    "PRIV-49",
                    "CONSTRAINT 49: PrivilegeBits already in used.",
                ));
            }
        }
        return validate_next(after, &bits);
    }
    if declared_names.len() == 1 {
        return Err(failure(
            "PRIV-50",
            "CONSTRAINT 50: Singular aggregation is equivalent to existing privilege.",
        ));
    }
    validate_aggregate(before, name, &bits, &declared_names)
}

/// The checks of an aggregate definition: 51, 52, 53.
fn validate_aggregate(
    before: &MemoryNode,
    name: &str,
    bits: &PrivilegeBits,
    declared_names: &[String],
) -> EditResult<()> {
    let definitions: BTreeMap<&str, Vec<String>> = before
        .children
        .iter()
        .map(|(existing, definition)| (existing.as_str(), declared(definition)))
        .collect();
    for aggregate in declared_names {
        if !definitions.contains_key(aggregate.as_str()) {
            return Err(failure(
                "PRIV-51",
                format!(
                    "CONSTRAINT 51: Declared aggregate '{aggregate}' is not a registered privilege."
                ),
            ));
        }
        if is_circular(name, aggregate, &definitions, 0) {
            return Err(failure(
                "PRIV-52",
                format!(
                    "CONSTRAINT 52: Detected circular aggregation within custom privilege caused \
                     by {aggregate}"
                ),
            ));
        }
    }
    let resolved = resolve_aggregates(declared_names, &definitions, 0)?;
    for (existing, existing_declared) in &definitions {
        if existing_declared.is_empty() {
            continue;
        }
        let same_declared = {
            let mut left: Vec<&String> = declared_names.iter().collect();
            let mut right: Vec<&String> = existing_declared.iter().collect();
            left.sort();
            left.dedup();
            right.sort();
            right.dedup();
            left == right
        };
        if same_declared || resolved == resolve_aggregates(existing_declared, &definitions, 0)? {
            return Err(failure(
                "PRIV-53",
                format!(
                    "CONSTRAINT 53: Custom aggregate privilege '{name}' is already covered by \
                     '{existing}'"
                ),
            ));
        }
    }
    let mut expected = PrivilegeBits(Vec::new());
    for aggregate in declared_names {
        expected = expected.or(&bits_of(before, aggregate)?);
    }
    if *bits != expected {
        return Err(failure(
            "PRIV-53",
            "CONSTRAINT 53: Invalid privilege bits for aggregated privilege definition.",
        ));
    }
    Ok(())
}

/// The depth past which aggregation chains are not followed: the store is
/// refused rather than walked without bound.
const MAXIMUM_AGGREGATION_DEPTH: usize = 256;

fn is_circular(
    name: &str,
    aggregate: &str,
    definitions: &BTreeMap<&str, Vec<String>>,
    depth: usize,
) -> bool {
    if name == aggregate {
        return true;
    }
    if depth > MAXIMUM_AGGREGATION_DEPTH {
        return true;
    }
    let Some(declared) = definitions.get(aggregate) else {
        return false;
    };
    let mut circular = false;
    for member in declared {
        if member == name {
            return true;
        }
        if definitions.contains_key(member.as_str()) {
            circular = is_circular(name, member, definitions, depth + 1);
        }
    }
    circular
}

/// `resolveAggregates`: the non-aggregate privileges a declared set
/// resolves to.
fn resolve_aggregates(
    declared_names: &[String],
    definitions: &BTreeMap<&str, Vec<String>>,
    depth: usize,
) -> EditResult<std::collections::BTreeSet<String>> {
    if depth > MAXIMUM_AGGREGATION_DEPTH {
        return Err(failure(
            "R-privilege-bits",
            "the stored aggregation is deeper than froe follows",
        ));
    }
    let mut resolved = std::collections::BTreeSet::new();
    for name in declared_names {
        let Some(members) = definitions.get(name.as_str()) else {
            return Err(failure(
                "PRIV-47",
                format!(
                    "CONSTRAINT 47: Invalid declared aggregate name {name}: Unknown privilege."
                ),
            ));
        };
        if members.is_empty() {
            resolved.insert(name.clone());
        } else {
            resolved.extend(resolve_aggregates(members, definitions, depth + 1)?);
        }
    }
    Ok(resolved)
}

/// `validateNext`: the stored `rep:next` must be `bits.nextBits()`.
fn validate_next(after: &MemoryNode, bits: &PrivilegeBits) -> EditResult<()> {
    if PrivilegeBits::of(after, "rep:next")? == bits.next() {
        Ok(())
    } else {
        Err(failure("PRIV-43", "CONSTRAINT 43: Next bits not updated"))
    }
}

/// `JcrAllCommitHook` for the privilege `name` added to `privileges`.
pub(super) fn update_jcr_all(privileges: &mut MemoryNode, name: &str) -> EditResult<()> {
    if name == "jcr:all" {
        return Ok(());
    }
    let added = privileges.children[name].clone();
    let Some(all) = privileges.children.get_mut("jcr:all") else {
        return Err(failure(
            "R-privilege-bits",
            "the store has no jcr:all definition for JcrAllCommitHook to update",
        ));
    };
    let mut aggregates = all.names("rep:aggregates");
    if !aggregates.iter().any(|aggregate| aggregate == name) {
        aggregates.push(name.to_owned());
        all.set_names("rep:aggregates", aggregates);
    }
    if !added.has_property("rep:aggregates") {
        let bits = PrivilegeBits::of(all, "rep:bits")?.or(&PrivilegeBits::of(&added, "rep:bits")?);
        all.set("rep:bits", bits.to_property());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::PrivilegeBits;

    #[test]
    fn bits_advance_as_privilege_bits_does() {
        assert_eq!(
            PrivilegeBits(vec![1 << 21]).next(),
            PrivilegeBits(vec![1 << 22])
        );
        let limit = i64::MAX / 2;
        assert_eq!(
            PrivilegeBits(vec![limit - 1]).next(),
            PrivilegeBits(vec![(limit - 1) << 1])
        );
        assert_eq!(
            PrivilegeBits(vec![limit + 1]).next(),
            PrivilegeBits(vec![0, 1])
        );
        assert_eq!(PrivilegeBits(vec![0, 1]).next(), PrivilegeBits(vec![0, 2]));
        assert_eq!(
            PrivilegeBits(vec![3]).or(&PrivilegeBits(vec![4, 1])),
            PrivilegeBits(vec![7, 1])
        );
    }
}
