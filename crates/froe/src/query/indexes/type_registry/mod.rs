//! The node-type registry as a query reads it: the primary and mixin type
//! sets a selector's filter carries, in Java `HashSet` order, and the
//! `NodeTypeInfo` view the engine and the indexes consult.
//!
//! QE §4.1, QI §2.5 and QL §4.3–§4.4 specify it. Task 1328
//! `read-node-type-sets` of plan 0013 fills this module.
//!
//! Oak reads the registry through `NodeStateNodeTypeInfoProvider`
//! (`oak-core` `query/NodeStateNodeTypeInfoProvider.java`, 1.90.0), and
//! froe mirrors its shape so that it reads what Oak reads, when Oak reads
//! it:
//!
//! * the provider's constructor reads `baseState/jcr:system/jcr:nodeTypes`
//!   ([`TypeRegistry::new`]);
//! * `getNodeTypeInfo(name)` looks the type node up
//!   ([`TypeRegistry::node_type_info`]), missing when any step is;
//! * each `NodeStateNodeTypeInfo` method reads one property of that node,
//!   only when it is called ([`TypeNode`]):
//!   * `exists()` — the type node exists;
//!   * `getNodeTypeName()` — `getName("jcr:nodeTypeName")`;
//!   * `getSuperTypes()`, `getPrimarySubTypes()`, `getMixinSubTypes()` —
//!     `SetUtils.toSet(getNames("rep:supertypes" | "rep:primarySubtypes" |
//!     "rep:mixinSubtypes"))`: `new HashSet<>()` and one `add` per stored
//!     name in stored order (`oak-commons`
//!     `commons/collections/SetUtils.java`), a fresh set on every call;
//!   * `isMixin()` — `getBoolean("jcr:isMixin")`;
//!   * `getNamesSingleValuesProperties()` —
//!     `getNames("rep:namedSingleValuedProperties")`, in stored order.
//!
//! **Strict reads.** A segment store's `getNames`, `getName` and
//! `getBoolean` (`oak-segment-tar` `SegmentNodeState.getValuesAsStrings`
//! and `getValueAsString`, identical at the 1.90.0 tag) look the property
//! up in the node's template and answer only when its template type is
//! exactly `NAMES`, `NAME` or `BOOLEAN` (`getBoolean` is
//! `"true".equals(getValueAsString(name, BOOLEAN))`). Any other type reads
//! as absent — an empty list, `null`, `false` — and **never throws**: the
//! values of a wrongly typed property are not even read. Only reading the
//! records themselves can fail (a missing segment raises Oak's
//! `SegmentNotFoundException`), so a query fails on a broken type node
//! only when it reads that very property of it. froe checks the template
//! type the same way before it reads any value.
//!
//! An unknown type is a missing node: it does not exist, its sets are
//! empty and it is not a mixin; the parser answers it with
//! `unknown node type` (QL §4.4).
//!
//! The [`NodeTypeInfo`] trait cannot carry a read failure, so it answers a
//! failed read as a missing node would. The places Oak reads the registry
//! — the parser's lookup, `exists()` and wildcard columns (QL §4.3–§4.4)
//! and the `SelectorImpl` constructor ([`selector_type_sets`]) — read
//! through the fallible [`TypeNode`] instead, so a failure surfaces where
//! Oak's would.

#![allow(
    dead_code,
    reason = "the registry view the parsers, selectors and node-type index of plan 0013 read"
)]

use crate::content::NodeState;
use crate::content::node::PropertyValues;
use crate::content::property::{PropertyType, PropertyValue};
use crate::error::Result;
use crate::java_hash::{GenericJavaHashSet, JavaHashed};
use crate::query::model::index_api::NodeTypeInfo;

/// `NT_BASE`: the selector type that matches every node.
pub(crate) const NT_BASE: &str = "nt:base";

/// `NodeStateNodeTypeInfoProvider` over one base state.
#[derive(Clone, Debug)]
pub(crate) struct TypeRegistry<'provider> {
    /// `jcr:system/jcr:nodeTypes`; `None` when missing.
    types: Option<NodeState<'provider>>,
}

impl<'provider> TypeRegistry<'provider> {
    /// The provider's constructor: `root`'s `jcr:system/jcr:nodeTypes`,
    /// which may be missing (then every type is unknown).
    pub(crate) fn new(root: &NodeState<'provider>) -> Result<Self> {
        let types = match root.child_node("jcr:system")? {
            Some(system) => system.child_node("jcr:nodeTypes")?,
            None => None,
        };
        Ok(Self { types })
    }

    /// `getNodeTypeInfo(name)`: the type node, looked up now; its
    /// properties are read when asked.
    pub(crate) fn node_type_info(&self, name: &str) -> Result<TypeNode<'provider>> {
        let node = match &self.types {
            Some(types) => types.child_node(name)?,
            None => None,
        };
        Ok(TypeNode { node })
    }
}

/// `NodeStateNodeTypeInfo`: one type node, possibly missing. Each method
/// reads its property when called and can fail only where Oak's read
/// throws.
#[derive(Clone, Debug)]
pub(crate) struct TypeNode<'provider> {
    node: Option<NodeState<'provider>>,
}

/// Which strict getter reads a property.
#[derive(Clone, Copy)]
enum Strict {
    /// `getNames`: a multi-valued `NAMES`.
    Names,
    /// `getName`: a single `NAME`.
    Name,
    /// `getBoolean`: a single `BOOLEAN`.
    Boolean,
}

impl TypeNode<'_> {
    /// `exists()`.
    pub(crate) fn exists(&self) -> bool {
        self.node.is_some()
    }

    /// The values of `name` when its template type is exactly what `strict`
    /// reads; `None` (absent) otherwise, without reading any value.
    fn strict(&self, name: &str, strict: Strict) -> Result<Option<PropertyValues>> {
        let Some(node) = &self.node else {
            return Ok(None);
        };
        let template = node.template()?;
        let Some((_, property)) = template.property_by_name(name) else {
            return Ok(None);
        };
        let wanted = match strict {
            Strict::Names => (PropertyType::Name, true),
            Strict::Name => (PropertyType::Name, false),
            Strict::Boolean => (PropertyType::Boolean, false),
        };
        if (property.property_type, property.is_multiple) != wanted {
            return Ok(None);
        }
        Ok(node.property(name)?.map(|property| property.values))
    }

    /// `getNames(name)`: stored order, empty when absent or not `NAMES`.
    fn names(&self, name: &str) -> Result<Vec<String>> {
        Ok(match self.strict(name, Strict::Names)? {
            Some(PropertyValues::Multiple(values)) => {
                values.iter().filter_map(PropertyValue::as_text).collect()
            }
            _ => Vec::new(),
        })
    }

    /// `getNodeTypeName()`: `jcr:nodeTypeName` as a single `NAME`; `None`
    /// is Oak's `null`.
    pub(crate) fn node_type_name(&self) -> Result<Option<String>> {
        Ok(match self.strict("jcr:nodeTypeName", Strict::Name)? {
            Some(PropertyValues::Single(value)) => value.as_text(),
            _ => None,
        })
    }

    /// `isMixin()`: `jcr:isMixin` is a single `BOOLEAN` `true`.
    pub(crate) fn is_mixin(&self) -> Result<bool> {
        Ok(matches!(
            self.strict("jcr:isMixin", Strict::Boolean)?,
            Some(PropertyValues::Single(PropertyValue::Boolean(true)))
        ))
    }

    /// `getSuperTypes()`.
    pub(crate) fn supertypes(&self) -> Result<GenericJavaHashSet<String>> {
        Ok(to_set(self.names("rep:supertypes")?))
    }

    /// `getPrimarySubTypes()`.
    pub(crate) fn primary_subtypes(&self) -> Result<GenericJavaHashSet<String>> {
        Ok(to_set(self.names("rep:primarySubtypes")?))
    }

    /// `getMixinSubTypes()`.
    pub(crate) fn mixin_subtypes(&self) -> Result<GenericJavaHashSet<String>> {
        Ok(to_set(self.names("rep:mixinSubtypes")?))
    }

    /// `getNamesSingleValuesProperties()`: the selector's wildcard columns
    /// (QL §4.3), in stored order.
    pub(crate) fn named_single_valued_properties(&self) -> Result<Vec<String>> {
        self.names("rep:namedSingleValuedProperties")
    }
}

/// `SetUtils.toSet(iterable)`: `new HashSet<>()`, then one `add` per name
/// in stored order.
fn to_set(names: Vec<String>) -> GenericJavaHashSet<String> {
    let mut set = GenericJavaHashSet::new();
    set.add_all(names);
    set
}

/// The trait answers a failed read as a missing node; see the module
/// documentation for where Oak's reads happen instead.
impl NodeTypeInfo for TypeRegistry<'_> {
    fn exists(&self, name: &str) -> bool {
        self.node_type_info(name)
            .is_ok_and(|node_type| node_type.exists())
    }

    fn is_mixin(&self, name: &str) -> bool {
        self.node_type_info(name)
            .and_then(|node_type| node_type.is_mixin())
            .unwrap_or(false)
    }

    fn supertypes(&self, name: &str) -> GenericJavaHashSet<String> {
        self.node_type_info(name)
            .and_then(|node_type| node_type.supertypes())
            .unwrap_or_default()
    }

    fn primary_subtypes(&self, name: &str) -> GenericJavaHashSet<String> {
        self.node_type_info(name)
            .and_then(|node_type| node_type.primary_subtypes())
            .unwrap_or_default()
    }

    fn mixin_subtypes(&self, name: &str) -> GenericJavaHashSet<String> {
        self.node_type_info(name)
            .and_then(|node_type| node_type.mixin_subtypes())
            .unwrap_or_default()
    }

    fn named_single_valued_properties(&self, name: &str) -> Vec<String> {
        self.node_type_info(name)
            .and_then(|node_type| node_type.named_single_valued_properties())
            .unwrap_or_default()
    }
}

/// The type sets a selector carries (`SelectorImpl` constructor, QE §4.1):
/// what its filter's `getSupertypes`, `getPrimaryTypes` and
/// `getMixinTypes` answer and what `evaluateTypeMatch` tests.
///
/// **A `null` name** (task 1375 review finding F7b). A type node with no
/// single-`NAME` `jcr:nodeTypeName` gives `getNodeTypeName()` = `null`,
/// which is not `nt:base`, and the constructor adds that `null` to
/// `supertypes` and to `primaryTypes` (or `mixinTypes` for a mixin). The
/// sets here hold the stored names only; [`SelectorTypeSets::null_in`]
/// says which of Oak's sets also hold `null`, and [`with_null`] gives such
/// a set's iteration order. No content node has a `null` type, so the
/// membership tests answer alike (the type's own nodes no longer match
/// it, only its subtypes'); the readers that print the name or iterate a
/// set reach the `null` (`tests/fixtures/query-review-1375-f7b/`):
/// `SelectorImpl.toString()`'s `quote(null)` in every plan text, the node
/// type index's and the hybrid index's `PropertyIndexUtil.encode`, and a
/// Lucene rule's node-type terms.
#[derive(Clone, Debug)]
pub(crate) struct SelectorTypeSets {
    /// `nodeTypeName`: `getNodeTypeName()`; `None` is Oak's `null`.
    pub(crate) node_type_name: Option<String>,
    /// `matchesAllTypes`: the type is `nt:base`.
    pub(crate) matches_all_types: bool,
    /// `isMixin()` as the constructor read it (false for `nt:base`, where
    /// it is not read): the set a `null` name went into.
    pub(crate) is_mixin: bool,
    /// `getSuperTypes()` plus the type itself; empty for `nt:base`.
    pub(crate) supertypes: GenericJavaHashSet<String>,
    /// `getPrimarySubTypes()` plus the type itself when it is not a mixin;
    /// empty for `nt:base`.
    pub(crate) primary_types: GenericJavaHashSet<String>,
    /// `getMixinSubTypes()` plus the type itself when it is a mixin; empty
    /// for `nt:base`.
    pub(crate) mixin_types: GenericJavaHashSet<String>,
}

impl SelectorTypeSets {
    /// Whether Oak's `set` holds `null` ([`null_in`]).
    pub(crate) fn null_in(&self, set: TypeSet) -> bool {
        null_in(self.node_type_name.as_deref(), self.is_mixin, set)
    }
}

/// One of the three type sets of a selector or its filter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TypeSet {
    /// `supertypes`.
    Supertypes,
    /// `primaryTypes`.
    PrimaryTypes,
    /// `mixinTypes`.
    MixinTypes,
}

/// Whether Oak's `set` holds `null`, for a selector whose
/// `getNodeTypeName()` was `node_type_name` and `isMixin()` `is_mixin`.
pub(crate) fn null_in(node_type_name: Option<&str>, is_mixin: bool, set: TypeSet) -> bool {
    node_type_name.is_none()
        && match set {
            TypeSet::Supertypes => true,
            TypeSet::PrimaryTypes => !is_mixin,
            TypeSet::MixinTypes => is_mixin,
        }
}

/// A member of a type set as Oak holds it: a name, or `null` (`hashCode`
/// 0, equal only to itself).
#[derive(Clone, Debug, PartialEq, Eq)]
struct NullableName(Option<String>);

impl JavaHashed for NullableName {
    fn java_hash_code(&self) -> i32 {
        self.0.as_ref().map_or(0, JavaHashed::java_hash_code)
    }

    fn java_equals(&self, other: &Self) -> bool {
        self.0 == other.0
    }

    fn java_compare_to(&self, other: &Self) -> Option<std::cmp::Ordering> {
        match (&self.0, &other.0) {
            (Some(left), Some(right)) => left.java_compare_to(right),
            _ => None,
        }
    }
}

/// Oak's set: the names of `set` plus `null` when `null` is true, in the
/// image's iteration order (`None` is the `null`).
///
/// Oak added `null` after the names. A `HashMap` lists its slots in order
/// and each slot's keys in insertion order, and a resize keeps that order
/// within each slot it splits, so adding the names in `set`'s own
/// iteration order and then `null` to a fresh set gives Oak's table and
/// order.
pub(crate) fn with_null(set: &GenericJavaHashSet<String>, null: bool) -> Vec<Option<String>> {
    let mut nullable = GenericJavaHashSet::new();
    for name in set.iter() {
        nullable.insert(NullableName(Some(name.clone())));
    }
    if null {
        nullable.insert(NullableName(None));
    }
    nullable.iter().map(|name| name.0.clone()).collect()
}

/// The `SelectorImpl` constructor's reads and sets, in its order:
///
/// ```java
/// nodeTypeName = info.getNodeTypeName();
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
/// table size and the order the stored names iterate in. A read failure is
/// the constructor's. A `null` name (no single-`NAME`
/// `jcr:nodeTypeName`) is recorded rather than added
/// ([`SelectorTypeSets`]).
pub(crate) fn selector_type_sets(info: &TypeNode<'_>) -> Result<SelectorTypeSets> {
    let node_type_name = info.node_type_name()?;
    if node_type_name.as_deref() == Some(NT_BASE) {
        return Ok(SelectorTypeSets {
            node_type_name,
            matches_all_types: true,
            is_mixin: false,
            supertypes: GenericJavaHashSet::new(),
            primary_types: GenericJavaHashSet::new(),
            mixin_types: GenericJavaHashSet::new(),
        });
    }
    let mut supertypes = info.supertypes()?;
    if let Some(name) = &node_type_name {
        supertypes.insert(name.clone());
    }
    let mut primary_types = info.primary_subtypes()?;
    let mut mixin_types = info.mixin_subtypes()?;
    let is_mixin = info.is_mixin()?;
    if let Some(name) = &node_type_name {
        if is_mixin {
            mixin_types.insert(name.clone());
        } else {
            primary_types.insert(name.clone());
        }
    }
    Ok(SelectorTypeSets {
        node_type_name,
        matches_all_types: false,
        is_mixin,
        supertypes,
        primary_types,
        mixin_types,
    })
}

#[cfg(test)]
mod tests {
    //! The registry over a fixture shaped as Oak's `TypeRegistration`
    //! stores it. Every expected order is Java `HashSet` iteration order,
    //! worked out from `String.hashCode` outside froe: the bucket
    //! `(h ^ h >>> 16) & (n - 1)` of a table that starts at 16 and doubles
    //! past three quarters full, then insertion order within a bucket.

    use super::{
        NT_BASE, NodeTypeInfo, NullableName, SelectorTypeSets, TypeRegistry, TypeSet,
        selector_type_sets, with_null,
    };
    use crate::content::NodeState;
    use crate::content::property::PropertyType;
    use crate::error::Error;
    use crate::java_hash::GenericJavaHashSet;
    use crate::segment::record::RecordIdentifier;
    use crate::writer::content_edit::fixture::{Node, write, writer};
    use crate::writer::memory_segments::MemorySegments;
    use crate::writer::record_writer::{
        ChildNodesToWrite, PropertyToWrite, PropertyValuesToWrite, sort_properties_for_template,
    };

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
            )
            .child(
                "qe:Nameless",
                Node::typed("rep:NodeType")
                    .string("jcr:nodeTypeName", "qe:Nameless")
                    .boolean("jcr:isMixin", false)
                    .names("rep:supertypes", &["nt:folder", NT_BASE])
                    .names("rep:primarySubtypes", &["qe:NamelessChild"]),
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

    /// The `SelectorImpl` constructor's sets for `name`.
    fn sets(registry: &TypeRegistry<'_>, name: &str) -> SelectorTypeSets {
        selector_type_sets(&registry.node_type_info(name).unwrap()).unwrap()
    }

    fn node_type_name(registry: &TypeRegistry<'_>, name: &str) -> Option<String> {
        registry
            .node_type_info(name)
            .unwrap()
            .node_type_name()
            .unwrap()
    }

    fn with_registry(check: impl FnOnce(&TypeRegistry<'_>)) {
        let (segments, head) = store(&registry_root());
        let registry = TypeRegistry::new(&NodeState::new(&segments, head)).unwrap();
        check(&registry);
    }

    #[test]
    fn a_sub_typed_folder_selector_carries_qe_14_case_5_sets() {
        with_registry(|registry| {
            let sets = sets(registry, "sling:Folder");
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
            let sets = sets(registry, "nt:folder");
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
            let sets = sets(registry, "mix:referenceable");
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
            let sets = sets(registry, "qe:Tagged");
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
            let sets = sets(registry, NT_BASE);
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
            let sets = sets(registry, "sling:OrderedFolder");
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
            assert_eq!(node_type_name(registry, "qe:Nope"), None);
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
            assert_eq!(node_type_name(registry, "qe:Loose"), None);
            assert_eq!(
                node_type_name(registry, "sling:Folder").as_deref(),
                Some("sling:Folder")
            );
            // No single-NAME jcr:nodeTypeName: Oak's null, which the
            // selector carries (it used to be refused, task 1375's F7b).
            let loose = sets(registry, "qe:Loose");
            assert_eq!(loose.node_type_name, None);
            assert!(!loose.matches_all_types);
            assert!(loose.supertypes.is_empty() && loose.mixin_types.is_empty());
            assert!(loose.null_in(TypeSet::Supertypes));
            assert!(loose.null_in(TypeSet::PrimaryTypes));
            assert!(!loose.null_in(TypeSet::MixinTypes));
        });
    }

    /// Task 1375 review finding F7b: a type node whose `jcr:nodeTypeName`
    /// is a STRING (`tests/fixtures/query-review-1375-f7b/`). Its stored
    /// sets are read as for any type; `null` stands in for its own name, so
    /// its own nodes match only through a subtype.
    #[test]
    fn a_nameless_type_carries_null_in_place_of_its_name() {
        with_registry(|registry| {
            let sets = sets(registry, "qe:Nameless");
            assert_eq!(sets.node_type_name, None);
            assert!(!sets.matches_all_types && !sets.is_mixin);
            assert_eq!(names(&sets.supertypes), ["nt:folder", "nt:base"]);
            assert_eq!(names(&sets.primary_types), ["qe:NamelessChild"]);
            assert!(sets.mixin_types.is_empty());
            assert!(sets.null_in(TypeSet::Supertypes));
            assert!(sets.null_in(TypeSet::PrimaryTypes));
            assert!(!sets.null_in(TypeSet::MixinTypes));
            // `null` hashes to slot 0, after the names already there.
            let order = with_null(&sets.primary_types, true);
            assert_eq!(order.len(), 2);
            assert!(order.contains(&None));
            assert!(with_null(&sets.mixin_types, false).is_empty());
        });
    }

    /// [`with_null`] re-adds a set's names in its own order then `null`;
    /// that is the order of the set Oak built by adding the names in their
    /// original order then `null`, across the resizes the `null` causes.
    #[test]
    fn with_null_matches_adding_null_last() {
        use crate::java_hash::GenericJavaHashSet as Set;
        for count in 0..40 {
            // Scrambled insertion order, some names sharing a slot.
            let names: Vec<String> = (0..count)
                .map(|index| format!("ns{}:T{}", (index * 7) % 5, (index * 13) % 41))
                .collect();
            let mut stored = Set::new();
            let mut oak = Set::new();
            for name in &names {
                stored.insert(name.clone());
                oak.insert(NullableName(Some(name.clone())));
            }
            oak.insert(NullableName(None));
            let expected: Vec<Option<String>> = oak.iter().map(|name| name.0.clone()).collect();
            assert_eq!(with_null(&stored, true), expected, "{count} names");
        }
    }

    #[test]
    fn a_store_without_a_registry_knows_no_type() {
        let (segments, head) = store(&Node::typed("rep:root").child("content", Node::default()));
        let registry = TypeRegistry::new(&NodeState::new(&segments, head)).unwrap();
        assert!(!registry.exists(NT_BASE));
        assert!(registry.supertypes("nt:folder").is_empty());
        let (segments, head) = store(&Node::typed("rep:root").child("jcr:system", Node::default()));
        let registry = TypeRegistry::new(&NodeState::new(&segments, head)).unwrap();
        assert!(!registry.exists(NT_BASE));
    }

    /// A registry whose `qe:Broken` type node has a `NAMES`
    /// `rep:supertypes` and a wrongly typed (`STRINGS`) `rep:mixinSubtypes`
    /// whose values live in a segment the store does not have.
    fn broken_store() -> (MemorySegments, RecordIdentifier) {
        let mut elsewhere = writer();
        let lost = elsewhere.write_string("nt:base").unwrap();
        drop(elsewhere.finish().unwrap());
        let mut writer = writer();
        let mut single = |name: &str, property_type: PropertyType, value: &str| PropertyToWrite {
            name: name.to_owned(),
            property_type,
            values: PropertyValuesToWrite::Single(writer.write_string(value).unwrap()),
        };
        let mut properties = vec![
            single("jcr:nodeTypeName", PropertyType::Name, "qe:Broken"),
            single("jcr:isMixin", PropertyType::Boolean, "false"),
            PropertyToWrite {
                name: "rep:supertypes".to_owned(),
                property_type: PropertyType::Name,
                values: PropertyValuesToWrite::Multiple(vec![lost]),
            },
            PropertyToWrite {
                name: "rep:mixinSubtypes".to_owned(),
                property_type: PropertyType::String,
                values: PropertyValuesToWrite::Multiple(vec![lost]),
            },
        ];
        sort_properties_for_template(&mut properties);
        let broken = writer
            .write_node(
                Some("rep:NodeType"),
                &[],
                &ChildNodesToWrite::Zero,
                &properties,
            )
            .unwrap();
        let folder = write(
            &mut writer,
            &type_node("nt:folder", false)
                .names("rep:supertypes", &["nt:hierarchyNode", NT_BASE])
                .names("rep:primarySubtypes", &["sling:Folder"]),
        );
        let types = writer
            .write_node(
                Some("rep:NodeTypes"),
                &[],
                &ChildNodesToWrite::Many(vec![
                    ("nt:folder".to_owned(), folder),
                    ("qe:Broken".to_owned(), broken),
                ]),
                &[],
            )
            .unwrap();
        let only = |name: &str, node: RecordIdentifier| ChildNodesToWrite::One {
            name: name.to_owned(),
            node,
        };
        let system = writer
            .write_node(Some("rep:system"), &[], &only("jcr:nodeTypes", types), &[])
            .unwrap();
        let root = writer
            .write_node(Some("rep:root"), &[], &only("jcr:system", system), &[])
            .unwrap();
        (writer.finish().unwrap(), root)
    }

    #[test]
    fn an_unreadable_type_fails_only_the_reads_that_touch_it() {
        let (segments, head) = broken_store();
        // Reading the registry reads no type node.
        let registry = TypeRegistry::new(&NodeState::new(&segments, head)).unwrap();
        // Another type answers as ever.
        assert_eq!(
            names(&sets(&registry, "nt:folder").primary_types),
            ["nt:folder", "sling:Folder"]
        );
        let broken = registry.node_type_info("qe:Broken").unwrap();
        // Oak's getChildNode and exists() read no property.
        assert!(broken.exists());
        assert_eq!(
            broken.node_type_name().unwrap().as_deref(),
            Some("qe:Broken")
        );
        assert!(!broken.is_mixin().unwrap());
        assert!(broken.primary_subtypes().unwrap().is_empty());
        // A wrongly typed property reads as absent without its values
        // being read: SegmentNodeState checks the template type first.
        assert!(broken.mixin_subtypes().unwrap().is_empty());
        // The NAMES property's values are read, and fail as Oak's
        // SegmentNotFoundException does.
        assert!(matches!(
            broken.supertypes(),
            Err(Error::SegmentNotFound { .. })
        ));
        // The infallible trait cannot carry that: it answers as a missing
        // node would.
        assert!(registry.supertypes("qe:Broken").is_empty());
        // The SelectorImpl constructor fails on that type.
        assert!(matches!(
            selector_type_sets(&broken),
            Err(Error::SegmentNotFound { .. })
        ));
    }
}
