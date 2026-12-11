//! The node-type registry as a query reads it: the primary and mixin type
//! sets a selector's filter carries, in Java `HashSet` order, and the
//! `NodeTypeInfo` view the engine and the indexes consult.
//!
//! QE §4.1, QI §2.5 and QL §4.3–§4.4 specify it. Task 1328
//! `read-node-type-sets` of plan 0013 fills this module.
//!
//! Oak reads the registry through `NodeStateNodeTypeInfoProvider`
//! (`oak-core` `query/NodeStateNodeTypeInfoProvider.java`, 1.90.0): the
//! type node `baseState/jcr:system/jcr:nodeTypes/<name>`, missing when any
//! step is, and on it
//!
//! * `exists()` — the type node exists;
//! * `getNodeTypeName()` — `getName("jcr:nodeTypeName")`;
//! * `getSuperTypes()`, `getPrimarySubTypes()`, `getMixinSubTypes()` —
//!   `SetUtils.toSet(getNames("rep:supertypes" | "rep:primarySubtypes" |
//!   "rep:mixinSubtypes"))`, which is `new HashSet<>()` and one `add` per
//!   stored name in stored order (`oak-commons`
//!   `commons/collections/SetUtils.java`), a fresh set on every call;
//! * `isMixin()` — `getBoolean("jcr:isMixin")`;
//! * `getNamesSingleValuesProperties()` —
//!   `getNames("rep:namedSingleValuedProperties")`, in stored order.
//!
//! A segment store's `getNames`, `getName` and `getBoolean`
//! (`SegmentNodeState`) answer only for a property of exactly that type —
//! a multi-valued `NAMES`, a single `NAME`, a single `BOOLEAN` — and
//! otherwise as if it were absent. An unknown type is a missing node, so it
//! does not exist, its sets are empty and it is not a mixin; the parser
//! answers it with `unknown node type` (QL §4.4).
//!
//! froe reads the registry with the reader content edits already use
//! (`writer::content_edit::node_types`), which reads every flag and name
//! list in exactly that strict way. It reads every type node once, up
//! front, so the [`NodeTypeInfo`] answers cannot fail; a store whose
//! registry cannot be read fails [`TypeRegistry::read`] instead.

#![allow(
    dead_code,
    reason = "the registry view the parsers, selectors and node-type index of plan 0013 read"
)]

use std::collections::HashMap;

use crate::content::NodeState;
use crate::error::Result;
use crate::index::{strict_name, strict_names};
use crate::java_hash::GenericJavaHashSet;
use crate::query::model::index_api::NodeTypeInfo;
use crate::writer::content_edit::node_types::NodeTypeRegistry;

/// `NT_BASE`: the selector type that matches every node.
pub(crate) const NT_BASE: &str = "nt:base";

/// What one type node stores that a query reads.
#[derive(Clone, Debug, Default)]
struct TypeEntry {
    /// `jcr:nodeTypeName` (a single `NAME`).
    node_type_name: Option<String>,
    /// `jcr:isMixin` (a single `BOOLEAN` `true`).
    is_mixin: bool,
    /// `rep:supertypes`, stored order.
    supertypes: Vec<String>,
    /// `rep:primarySubtypes`, stored order.
    primary_subtypes: Vec<String>,
    /// `rep:mixinSubtypes`, stored order.
    mixin_subtypes: Vec<String>,
    /// `rep:namedSingleValuedProperties`, stored order.
    named_single_valued_properties: Vec<String>,
}

/// `NodeStateNodeTypeInfoProvider` over one base state: every type node
/// under `/jcr:system/jcr:nodeTypes`, by its node name.
#[derive(Clone, Debug, Default)]
pub(crate) struct TypeRegistry {
    types: HashMap<String, TypeEntry>,
}

impl TypeRegistry {
    /// The registry under `root`'s `/jcr:system/jcr:nodeTypes`; empty when
    /// there is none, as Oak's missing node answers every type as unknown.
    pub(crate) fn read(root: &NodeState<'_>) -> Result<Self> {
        let Some(type_nodes) = (match root.child_node("jcr:system")? {
            Some(system) => system.child_node("jcr:nodeTypes")?,
            None => None,
        }) else {
            return Ok(Self::default());
        };
        let registry = NodeTypeRegistry::new(root)?;
        let mut types = HashMap::new();
        for (name, _) in type_nodes.child_node_entries()? {
            let Some(node_type) = registry.get(&name)? else {
                continue;
            };
            let node = node_type.type_node();
            let entry = TypeEntry {
                node_type_name: strict_name(node.property("jcr:nodeTypeName")?.as_ref())
                    .map(str::to_owned),
                is_mixin: node_type.is_mixin,
                supertypes: node_type.supertypes.clone(),
                primary_subtypes: node_type.primary_subtypes.clone(),
                mixin_subtypes: node_type.mixin_subtypes.clone(),
                named_single_valued_properties: strict_names(
                    node.property("rep:namedSingleValuedProperties")?.as_ref(),
                )
                .unwrap_or_default(),
            };
            types.insert(name, entry);
        }
        Ok(Self { types })
    }

    /// `getNodeTypeName()`: the type node's `jcr:nodeTypeName`, `None` when
    /// the type is unknown or the property is not a single `NAME` (Oak's
    /// `null`). The selector's `nodeTypeName` is this value, not the name
    /// the statement looked the type up by (`SelectorImpl` constructor).
    pub(crate) fn node_type_name(&self, name: &str) -> Option<&str> {
        self.types
            .get(name)
            .and_then(|entry| entry.node_type_name.as_deref())
    }

    fn entry(&self, name: &str) -> Option<&TypeEntry> {
        self.types.get(name)
    }
}

/// `SetUtils.toSet(iterable)`: `new HashSet<>()`, then one `add` per name
/// in stored order.
fn to_set(names: &[String]) -> GenericJavaHashSet<String> {
    let mut set = GenericJavaHashSet::new();
    set.add_all(names.iter().cloned());
    set
}

impl NodeTypeInfo for TypeRegistry {
    fn exists(&self, name: &str) -> bool {
        self.types.contains_key(name)
    }

    fn is_mixin(&self, name: &str) -> bool {
        self.entry(name).is_some_and(|entry| entry.is_mixin)
    }

    fn supertypes(&self, name: &str) -> GenericJavaHashSet<String> {
        self.entry(name)
            .map_or_else(GenericJavaHashSet::new, |entry| to_set(&entry.supertypes))
    }

    fn primary_subtypes(&self, name: &str) -> GenericJavaHashSet<String> {
        self.entry(name)
            .map_or_else(GenericJavaHashSet::new, |entry| {
                to_set(&entry.primary_subtypes)
            })
    }

    fn mixin_subtypes(&self, name: &str) -> GenericJavaHashSet<String> {
        self.entry(name)
            .map_or_else(GenericJavaHashSet::new, |entry| {
                to_set(&entry.mixin_subtypes)
            })
    }

    fn named_single_valued_properties(&self, name: &str) -> Vec<String> {
        self.entry(name)
            .map(|entry| entry.named_single_valued_properties.clone())
            .unwrap_or_default()
    }
}

/// The type sets a selector carries (`SelectorImpl` constructor, QE §4.1):
/// what its filter's `getSupertypes`, `getPrimaryTypes` and
/// `getMixinTypes` answer and what `evaluateTypeMatch` tests.
#[derive(Clone, Debug)]
pub(crate) struct SelectorTypeSets {
    /// `matchesAllTypes`: the type is `nt:base`.
    pub(crate) matches_all_types: bool,
    /// `getSuperTypes()` plus the type itself; empty for `nt:base`.
    pub(crate) supertypes: GenericJavaHashSet<String>,
    /// `getPrimarySubTypes()` plus the type itself when it is not a mixin;
    /// empty for `nt:base`.
    pub(crate) primary_types: GenericJavaHashSet<String>,
    /// `getMixinSubTypes()` plus the type itself when it is a mixin; empty
    /// for `nt:base`.
    pub(crate) mixin_types: GenericJavaHashSet<String>,
}

/// The `SelectorImpl` constructor's sets for the type looked up as `name`
/// whose `getNodeTypeName()` is `node_type_name`:
///
/// ```java
/// matchesAllTypes = NT_BASE.equals(nodeTypeName);
/// if (!matchesAllTypes) {
///     supertypes = info.getSuperTypes(); supertypes.add(nodeTypeName);
///     primaryTypes = info.getPrimarySubTypes();
///     mixinTypes = info.getMixinSubTypes();
///     if (info.isMixin()) mixinTypes.add(nodeTypeName);
///     else primaryTypes.add(nodeTypeName);
/// } else { all three = Set.of(); }
/// ```
///
/// The added name goes in after the stored ones, so it can change the
/// table size and the order the stored names iterate in.
pub(crate) fn selector_type_sets(
    info: &dyn NodeTypeInfo,
    name: &str,
    node_type_name: &str,
) -> SelectorTypeSets {
    if node_type_name == NT_BASE {
        return SelectorTypeSets {
            matches_all_types: true,
            supertypes: GenericJavaHashSet::new(),
            primary_types: GenericJavaHashSet::new(),
            mixin_types: GenericJavaHashSet::new(),
        };
    }
    let mut supertypes = info.supertypes(name);
    supertypes.insert(node_type_name.to_owned());
    let mut primary_types = info.primary_subtypes(name);
    let mut mixin_types = info.mixin_subtypes(name);
    if info.is_mixin(name) {
        mixin_types.insert(node_type_name.to_owned());
    } else {
        primary_types.insert(node_type_name.to_owned());
    }
    SelectorTypeSets {
        matches_all_types: false,
        supertypes,
        primary_types,
        mixin_types,
    }
}

#[cfg(test)]
mod tests {
    //! The registry over a fixture shaped as Oak's `TypeRegistration`
    //! stores it. Every expected order is Java `HashSet` iteration order,
    //! worked out from `String.hashCode` outside froe: the bucket
    //! `(h ^ h >>> 16) & (n - 1)` of a table that starts at 16 and doubles
    //! past three quarters full, then insertion order within a bucket.

    use super::{NT_BASE, NodeTypeInfo, TypeRegistry, selector_type_sets};
    use crate::content::NodeState;
    use crate::content::property::PropertyType;
    use crate::java_hash::GenericJavaHashSet;
    use crate::segment::record::RecordIdentifier;
    use crate::writer::content_edit::fixture::{Node, write, writer};
    use crate::writer::memory_segments::MemorySegments;

    /// `mix:referenceable`'s primary subtypes: fourteen names, so the set
    /// grows to 32 slots.
    const REFERENCEABLE_PRIMARIES: [&str; 14] = [
        "nt:resource",
        "nt:frozenNode",
        "rep:Authorizable",
        "rep:User",
        "rep:Group",
        "rep:SystemUser",
        "rep:Token",
        "rep:Members",
        "nt:versionHistory",
        "nt:version",
        "oak:Resource",
        "rep:AuthorizableFolder",
        "sling:VanityPath",
        "nt:linkedFile",
    ];

    fn type_node(name: &str, mixin: bool) -> Node {
        Node::typed("rep:NodeType")
            .prop("jcr:nodeTypeName", PropertyType::Name, name)
            .boolean("jcr:isMixin", mixin)
    }

    fn registry_root() -> Node {
        let types = Node::typed("rep:NodeTypes")
            .child(
                NT_BASE,
                type_node(NT_BASE, false)
                    .names("rep:supertypes", &[])
                    .names(
                        "rep:primarySubtypes",
                        &["nt:folder", "sling:Folder", "sling:OrderedFolder"],
                    )
                    .names("rep:namedSingleValuedProperties", &["jcr:primaryType"]),
            )
            .child(
                "nt:folder",
                type_node("nt:folder", false)
                    .names(
                        "rep:supertypes",
                        &["nt:hierarchyNode", "mix:created", NT_BASE],
                    )
                    .names(
                        "rep:primarySubtypes",
                        &["sling:Folder", "sling:OrderedFolder"],
                    ),
            )
            .child(
                "sling:Folder",
                type_node("sling:Folder", false)
                    .names(
                        "rep:supertypes",
                        &["nt:folder", "nt:hierarchyNode", "mix:created", NT_BASE],
                    )
                    .names("rep:primarySubtypes", &["sling:OrderedFolder"])
                    .names(
                        "rep:namedSingleValuedProperties",
                        &["jcr:primaryType", "jcr:created", "jcr:createdBy"],
                    ),
            )
            .child(
                "sling:OrderedFolder",
                type_node("sling:OrderedFolder", false)
                    .names(
                        "rep:supertypes",
                        &[
                            "sling:Folder",
                            "nt:folder",
                            "nt:hierarchyNode",
                            "mix:created",
                            NT_BASE,
                        ],
                    )
                    .names("rep:primarySubtypes", &[]),
            )
            .child(
                "mix:referenceable",
                type_node("mix:referenceable", true)
                    .names("rep:supertypes", &[])
                    .names("rep:primarySubtypes", &REFERENCEABLE_PRIMARIES)
                    .names("rep:mixinSubtypes", &["mix:versionable", "qe:Tagged"])
                    .names("rep:namedSingleValuedProperties", &["jcr:uuid"]),
            )
            .child(
                "qe:Tagged",
                type_node("qe:Tagged", true).names("rep:supertypes", &["mix:referenceable"]),
            )
            .child(
                "qe:Loose",
                Node::typed("rep:NodeType")
                    .string("jcr:nodeTypeName", "qe:Loose")
                    .string("jcr:isMixin", "true")
                    .multiple("rep:supertypes", PropertyType::String, &["nt:base"])
                    .prop("rep:primarySubtypes", PropertyType::Name, "qe:Sub")
                    .multiple("rep:mixinSubtypes", PropertyType::Path, &["qe:Mix"])
                    .prop(
                        "rep:namedSingleValuedProperties",
                        PropertyType::Name,
                        "jcr:title",
                    ),
            );
        Node::typed("rep:root").child(
            "jcr:system",
            Node::typed("rep:system").child("jcr:nodeTypes", types),
        )
    }

    fn store(root: &Node) -> (MemorySegments, RecordIdentifier) {
        let mut writer = writer();
        let head = write(&mut writer, root);
        (writer.finish().unwrap(), head)
    }

    fn names(set: &GenericJavaHashSet<String>) -> Vec<&str> {
        set.iter().map(String::as_str).collect()
    }

    fn with_registry(check: impl FnOnce(&TypeRegistry)) {
        let (segments, head) = store(&registry_root());
        let registry = TypeRegistry::read(&NodeState::new(&segments, head)).unwrap();
        check(&registry);
    }

    #[test]
    fn a_sub_typed_folder_selector_carries_qe_14_case_5_sets() {
        with_registry(|registry| {
            let sets = selector_type_sets(registry, "sling:Folder", "sling:Folder");
            assert!(!sets.matches_all_types);
            // Same bucket: the stored subtype first, then the type itself.
            assert_eq!(
                names(&sets.primary_types),
                ["sling:OrderedFolder", "sling:Folder"]
            );
            assert!(sets.mixin_types.is_empty());
            assert_eq!(
                names(&sets.supertypes),
                [
                    "nt:hierarchyNode",
                    "nt:folder",
                    "nt:base",
                    "sling:Folder",
                    "mix:created"
                ]
            );
        });
    }

    #[test]
    fn a_folder_selector_carries_qi_8_1_case_16_sets() {
        with_registry(|registry| {
            // The stored set alone keeps sling:Folder before
            // sling:OrderedFolder, which share a bucket.
            assert_eq!(
                names(&registry.primary_subtypes("nt:folder")),
                ["sling:Folder", "sling:OrderedFolder"]
            );
            let sets = selector_type_sets(registry, "nt:folder", "nt:folder");
            assert_eq!(
                names(&sets.primary_types),
                ["nt:folder", "sling:Folder", "sling:OrderedFolder"]
            );
            assert!(sets.mixin_types.is_empty());
            assert_eq!(
                names(&sets.supertypes),
                ["nt:hierarchyNode", "nt:folder", "nt:base", "mix:created"]
            );
        });
    }

    #[test]
    fn a_mixin_selector_carries_qe_14_case_6_sets() {
        with_registry(|registry| {
            assert!(registry.is_mixin("mix:referenceable"));
            let sets = selector_type_sets(registry, "mix:referenceable", "mix:referenceable");
            assert_eq!(
                names(&sets.mixin_types),
                ["qe:Tagged", "mix:versionable", "mix:referenceable"]
            );
            // Fourteen names: the set grew to 32 slots; a mixin's own name
            // goes to the mixin set only.
            assert_eq!(
                names(&sets.primary_types),
                [
                    "rep:Group",
                    "nt:versionHistory",
                    "oak:Resource",
                    "nt:linkedFile",
                    "rep:Token",
                    "nt:version",
                    "rep:Members",
                    "rep:AuthorizableFolder",
                    "sling:VanityPath",
                    "rep:SystemUser",
                    "nt:frozenNode",
                    "nt:resource",
                    "rep:User",
                    "rep:Authorizable"
                ]
            );
            assert_eq!(names(&sets.supertypes), ["mix:referenceable"]);
        });
    }

    #[test]
    fn a_custom_mixin_without_subtypes_carries_only_itself() {
        with_registry(|registry| {
            assert!(registry.is_mixin("qe:Tagged"));
            assert!(registry.primary_subtypes("qe:Tagged").is_empty());
            assert!(registry.mixin_subtypes("qe:Tagged").is_empty());
            let sets = selector_type_sets(registry, "qe:Tagged", "qe:Tagged");
            assert!(sets.primary_types.is_empty());
            assert_eq!(names(&sets.mixin_types), ["qe:Tagged"]);
            assert_eq!(names(&sets.supertypes), ["qe:Tagged", "mix:referenceable"]);
            assert!(
                registry
                    .named_single_valued_properties("qe:Tagged")
                    .is_empty()
            );
        });
    }

    #[test]
    fn nt_base_matches_all_types_with_empty_sets() {
        with_registry(|registry| {
            let sets = selector_type_sets(registry, NT_BASE, NT_BASE);
            assert!(sets.matches_all_types);
            assert!(sets.supertypes.is_empty());
            assert!(sets.primary_types.is_empty());
            assert!(sets.mixin_types.is_empty());
        });
    }

    #[test]
    fn an_ordered_folder_with_an_empty_subtype_list_has_no_subtypes() {
        with_registry(|registry| {
            assert!(registry.exists("sling:OrderedFolder"));
            assert!(registry.primary_subtypes("sling:OrderedFolder").is_empty());
            let sets = selector_type_sets(registry, "sling:OrderedFolder", "sling:OrderedFolder");
            assert_eq!(names(&sets.primary_types), ["sling:OrderedFolder"]);
        });
    }

    #[test]
    fn wildcard_columns_are_the_stored_names_in_stored_order() {
        with_registry(|registry| {
            assert_eq!(
                registry.named_single_valued_properties("sling:Folder"),
                ["jcr:primaryType", "jcr:created", "jcr:createdBy"]
            );
            assert_eq!(
                registry.named_single_valued_properties("mix:referenceable"),
                ["jcr:uuid"]
            );
            assert!(
                registry
                    .named_single_valued_properties("nt:folder")
                    .is_empty()
            );
        });
    }

    #[test]
    fn each_call_answers_a_fresh_set() {
        with_registry(|registry| {
            let mut first = registry.supertypes("sling:Folder");
            first.insert("qe:Extra".to_owned());
            assert_eq!(registry.supertypes("sling:Folder").len(), 4);
        });
    }

    #[test]
    fn an_unknown_type_does_not_exist_and_answers_nothing() {
        with_registry(|registry| {
            assert!(!registry.exists("qe:Nope"));
            assert!(!registry.is_mixin("qe:Nope"));
            assert!(registry.supertypes("qe:Nope").is_empty());
            assert!(registry.primary_subtypes("qe:Nope").is_empty());
            assert!(registry.mixin_subtypes("qe:Nope").is_empty());
            assert!(
                registry
                    .named_single_valued_properties("qe:Nope")
                    .is_empty()
            );
            assert_eq!(registry.node_type_name("qe:Nope"), None);
        });
    }

    #[test]
    fn properties_of_another_type_read_as_absent() {
        with_registry(|registry| {
            assert!(registry.exists("qe:Loose"));
            assert!(!registry.is_mixin("qe:Loose"));
            assert!(registry.supertypes("qe:Loose").is_empty());
            assert!(registry.primary_subtypes("qe:Loose").is_empty());
            assert!(registry.mixin_subtypes("qe:Loose").is_empty());
            assert!(
                registry
                    .named_single_valued_properties("qe:Loose")
                    .is_empty()
            );
            assert_eq!(registry.node_type_name("qe:Loose"), None);
            assert_eq!(
                registry.node_type_name("sling:Folder"),
                Some("sling:Folder")
            );
        });
    }

    #[test]
    fn a_store_without_a_registry_knows_no_type() {
        let (segments, head) = store(&Node::typed("rep:root").child("content", Node::default()));
        let registry = TypeRegistry::read(&NodeState::new(&segments, head)).unwrap();
        assert!(!registry.exists(NT_BASE));
        assert!(registry.supertypes("nt:folder").is_empty());
        let (segments, head) = store(&Node::typed("rep:root").child("jcr:system", Node::default()));
        let registry = TypeRegistry::read(&NodeState::new(&segments, head)).unwrap();
        assert!(!registry.exists(NT_BASE));
    }
}
