//! Privilege bits and names as the access-control code reads them
//! (`write-access-control.md` §2.5.1, §2.5.2, §3.6): `PrivilegeBits`,
//! `PrivilegeBitsProvider.getBits` and `getPrivilegeNames`, and
//! `JcrAllUtil.asPropertyState`.
//!
//! The registry is read from `/jcr:system/rep:privileges` of the state the
//! Oak component reads — the session's root for the manager, the before
//! root for `AccessControlValidator`, the after root for `PermissionHook`.
//! Its children are enumerated in the segment child map's order (the
//! `rep:Privileges` type is not orderable), which decides the order of
//! names sharing a Java hash bucket.

use crate::content::node::NodeState;
use crate::content::node::PropertyValues;
use crate::content::property::{PropertyType, PropertyValue};
use crate::error::Result;
use crate::java_hash::JavaHashSet;
use crate::writer::content_edit::model::{TypedProperty, TypedValue};

/// The non-aggregate built-in privileges, in `PrivilegeBits`' order of
/// allocation: the n-th has bit `1 << n`.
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

/// The built-in aggregates `PrivilegeBits.BUILT_IN` holds with fixed bits.
const BUILT_IN_AGGREGATES: [(&str, i64); 4] = [
    ("jcr:read", 3),
    ("jcr:modifyProperties", 28),
    ("jcr:write", 252),
    ("rep:write", 1276),
];

/// `JcrAllUtil.DYNAMIC_JCR_ALL_VALUE`.
const DYNAMIC_JCR_ALL: i64 = -1;

/// `PrivilegeBits`: the longs, compared by value. Trailing zero longs are
/// dropped, so the empty set is the empty list.
#[derive(Clone, PartialEq, Eq, Hash, Debug, Default)]
pub(crate) struct PrivilegeBits(Vec<i64>);

impl PrivilegeBits {
    /// The bits of `longs`.
    pub(crate) fn from_longs(longs: &[i64]) -> Self {
        let mut longs = longs.to_vec();
        while longs.last() == Some(&0) {
            longs.pop();
        }
        Self(longs)
    }

    /// `PrivilegeBits.BUILT_IN.get(name)`.
    pub(crate) fn built_in(name: &str) -> Option<Self> {
        if let Some(position) = BUILT_IN.iter().position(|built_in| *built_in == name) {
            return Some(Self(vec![1 << position]));
        }
        BUILT_IN_AGGREGATES
            .iter()
            .find(|(aggregate, _)| *aggregate == name)
            .map(|(_, bits)| Self(vec![*bits]))
    }

    /// Whether no bit is set.
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// `add`: every bit of either.
    pub(crate) fn union(&self, other: &Self) -> Self {
        let length = self.0.len().max(other.0.len());
        Self::from_longs(
            &(0..length)
                .map(|index| self.long(index) | other.long(index))
                .collect::<Vec<_>>(),
        )
    }

    /// `diff`: the bits of `self` that `other` lacks.
    pub(crate) fn difference(&self, other: &Self) -> Self {
        Self::from_longs(
            &(0..self.0.len())
                .map(|index| self.long(index) & !other.long(index))
                .collect::<Vec<_>>(),
        )
    }

    /// `includes(other)`: every bit of `other` is set here.
    pub(crate) fn includes(&self, other: &Self) -> bool {
        other
            .0
            .iter()
            .enumerate()
            .all(|(index, long)| self.long(index) & long == *long)
    }

    fn long(&self, index: usize) -> i64 {
        self.0.get(index).copied().unwrap_or(0)
    }

    /// `isBuiltin`: a single long that is one of `BUILT_IN`'s values.
    fn is_built_in(&self) -> bool {
        match self.0.as_slice() {
            [long] => {
                (0..BUILT_IN.len()).any(|position| *long == 1 << position)
                    || BUILT_IN_AGGREGATES.iter().any(|(_, bits)| bits == long)
            }
            _ => false,
        }
    }

    /// `asPropertyState`: always `LONGS`, `[0]` for no bits.
    fn to_longs(&self) -> Vec<i64> {
        if self.0.is_empty() {
            vec![0]
        } else {
            self.0.clone()
        }
    }
}

/// One child of `/jcr:system/rep:privileges`.
#[derive(Clone, Debug)]
pub(crate) struct PrivilegeDefinition {
    pub(crate) name: String,
    /// `PrivilegeBits.getInstance(tree)`: the built-in bits for a built-in
    /// name, the stored `rep:bits` otherwise.
    pub(crate) bits: PrivilegeBits,
    /// The declared `rep:aggregates`, `None` without the property.
    pub(crate) aggregates: Option<Vec<String>>,
    pub(crate) is_abstract: bool,
}

/// The privilege registry of one root, in child enumeration order.
#[derive(Clone, Debug, Default)]
pub(crate) struct Privileges {
    definitions: Vec<PrivilegeDefinition>,
}

impl Privileges {
    /// The registry under the content root `root`; empty without one.
    pub(crate) fn of_root(root: &NodeState<'_>) -> Result<Self> {
        let store = match root.child_node("jcr:system")? {
            Some(system) => system.child_node("rep:privileges")?,
            None => None,
        };
        let mut definitions = Vec::new();
        if let Some(store) = store {
            for (name, child) in store.child_node_entries()? {
                if name.starts_with(':') {
                    continue;
                }
                definitions.push(read_definition(name, &child)?);
            }
        }
        Ok(Self { definitions })
    }

    /// The definition `name`, if registered.
    pub(crate) fn definition(&self, name: &str) -> Option<&PrivilegeDefinition> {
        self.definitions
            .iter()
            .find(|definition| definition.name == name)
    }

    /// `PrivilegeBitsProvider.getBits(names)`: built-in names by their
    /// fixed bits, others by their definition; an unknown name is skipped.
    pub(crate) fn bits<'name>(&self, names: impl IntoIterator<Item = &'name str>) -> PrivilegeBits {
        let mut bits = PrivilegeBits::default();
        for name in names {
            if let Some(built_in) = PrivilegeBits::built_in(name) {
                bits = bits.union(&built_in);
            } else if let Some(definition) = self.definition(name) {
                bits = bits.union(&definition.bits);
            }
        }
        bits
    }

    /// `PrivilegeBitsProvider.getPrivilegeNames(bits)` (§2.5.1): the one
    /// definition with exactly these bits — the later one in enumeration
    /// order should two share them — else the maximal aggregates, in the
    /// iteration order of the `HashSet` that collects them.
    pub(crate) fn names(&self, bits: &PrivilegeBits) -> Vec<String> {
        if bits.is_empty() || self.definitions.is_empty() {
            return Vec::new();
        }
        if let Some(definition) = self
            .definitions
            .iter()
            .rev()
            .find(|definition| definition.bits == *bits)
        {
            return vec![definition.name.clone()];
        }
        let mut names = JavaHashSet::new();
        let mut aggregates = JavaHashSet::new();
        for definition in &self.definitions {
            if bits.includes(&definition.bits) {
                names.insert(definition.name.clone());
                for aggregate in definition.aggregates.iter().flatten() {
                    aggregates.insert(aggregate.clone());
                }
            }
        }
        // `AbstractSet.removeAll`: removing leaves the other keys' order.
        for aggregate in aggregates.iter().map(str::to_owned).collect::<Vec<_>>() {
            names.remove(&aggregate);
        }
        names.iter().map(str::to_owned).collect()
    }

    /// `JcrAllUtil.asPropertyState(rep:privileges, bits)` (§3.6): `[-1]`
    /// for bits that are not built-in and include `jcr:all`'s, the longs
    /// otherwise.
    pub(crate) fn store_value(&self, bits: &PrivilegeBits) -> TypedProperty {
        let all = self.bits(["jcr:all"]);
        let longs = if !bits.is_built_in() && bits.includes(&all) {
            vec![DYNAMIC_JCR_ALL]
        } else {
            bits.to_longs()
        };
        TypedProperty::multiple(
            PropertyType::Long,
            longs.into_iter().map(TypedValue::Long).collect(),
        )
        .unwrap_or_else(|_| unreachable!("every value is a LONG"))
    }
}

fn read_definition(name: String, node: &NodeState<'_>) -> Result<PrivilegeDefinition> {
    let bits = if let Some(bits) = PrivilegeBits::built_in(&name) {
        bits
    } else {
        let longs: Vec<i64> = match node.property("rep:bits")?.map(|property| property.values) {
            Some(PropertyValues::Single(value)) => long_of(&value).into_iter().collect(),
            Some(PropertyValues::Multiple(values)) => values.iter().filter_map(long_of).collect(),
            None => Vec::new(),
        };
        PrivilegeBits::from_longs(&longs)
    };
    let aggregates = node.property("rep:aggregates")?.map(|property| {
        let values = match property.values {
            PropertyValues::Single(value) => vec![value],
            PropertyValues::Multiple(values) => values,
        };
        values
            .into_iter()
            .filter_map(|value| match value {
                PropertyValue::Name(name) | PropertyValue::String(name) => Some(name),
                _ => None,
            })
            .collect()
    });
    let is_abstract = matches!(
        node.property("rep:isAbstract")?
            .map(|property| property.values),
        Some(PropertyValues::Single(PropertyValue::Boolean(true)))
    );
    Ok(PrivilegeDefinition {
        name,
        bits,
        aggregates,
        is_abstract,
    })
}

fn long_of(value: &PropertyValue) -> Option<i64> {
    match value {
        PropertyValue::Long(long) => Some(*long),
        _ => None,
    }
}
