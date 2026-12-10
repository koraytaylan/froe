//! `TypeRegistration.apply` (`write-registration-and-blobs.md` §3.3): the
//! compiled registry, rebuilt for every type whenever any type is added,
//! changed or removed.
//!
//! Three loops run over the types. The first visits them in the stored
//! child-map order of `jcr:nodeTypes` (§0.2), resets each type's compiled
//! lists, and compiles its definition children in the type node's own
//! child-map order — so of two property definitions with one key the
//! later wins, of two child definitions for one required type the
//! earlier. The other two visit the types in the order the builder's
//! `HashMap` copy iterates them (§0.3), with loop one's order inside each
//! bucket: the second merges supertypes depth-first in declared order
//! (with no cycle check: a type already being merged contributes what it
//! has so far) and completes `nt:base`, the third appends each type to its
//! supertypes' subtype lists. `rep:mixinSubtypes` is never reset, only
//! appended to.
//!
//! Alongside, it records the order each definition list receives its keys
//! in (a key put again keeps its place, as `HashMap.put` keeps it), which is what the in-memory registry's `HashMap`s
//! iterate by (§3.4): a type's own definitions in compile order, then each
//! merged supertype's keys it lacks, in that supertype's iteration order.

use std::collections::BTreeMap;

use crate::java_hash::JavaHashMap;
use crate::writer::content_edit::node_types::{
    DefinitionOrders, RESIDUAL_CHILDREN_LIST, RESIDUAL_PROPERTIES_LIST, named_children_list,
    named_properties_list,
};
use crate::writer::content_edit::problem::{EditError, EditResult};

use super::memory::MemoryNode;

const SUPERTYPES: &str = "rep:supertypes";
const PRIMARY_SUBTYPES: &str = "rep:primarySubtypes";
const MIXIN_SUBTYPES: &str = "rep:mixinSubtypes";
const MANDATORY_PROPERTIES: &str = "rep:mandatoryProperties";
const MANDATORY_CHILD_NODES: &str = "rep:mandatoryChildNodes";
const PROTECTED_PROPERTIES: &str = "rep:protectedProperties";
const PROTECTED_CHILD_NODES: &str = "rep:protectedChildNodes";
const NAMED_SINGLE_VALUED: &str = "rep:namedSingleValuedProperties";
const RESIDUAL_PROTECTED_PROPERTIES: &str = "rep:hasProtectedResidualProperties";
const RESIDUAL_PROTECTED_CHILD_NODES: &str = "rep:hasProtectedResidualChildNodes";
const NAMED_PROPERTIES: &str = "rep:namedPropertyDefinitions";
const RESIDUAL_PROPERTIES: &str = "rep:residualPropertyDefinitions";
const NAMED_CHILDREN: &str = "rep:namedChildNodeDefinitions";
const RESIDUAL_CHILDREN: &str = "rep:residualChildNodeDefinitions";

/// The lists `mergeSupertype` merges.
const MERGED_LISTS: [&str; 6] = [
    SUPERTYPES,
    MANDATORY_PROPERTIES,
    MANDATORY_CHILD_NODES,
    PROTECTED_PROPERTIES,
    PROTECTED_CHILD_NODES,
    NAMED_SINGLE_VALUED,
];

/// The definition subtrees `mergeSupertype` copies, with their depth.
const MERGED_SUBTREES: [(&str, u32); 4] = [
    (NAMED_PROPERTIES, 2),
    (RESIDUAL_PROPERTIES, 1),
    (NAMED_CHILDREN, 2),
    (RESIDUAL_CHILDREN, 1),
];

fn constraint(rule: &'static str, type_name: &str, message: impl std::fmt::Display) -> EditError {
    EditError::rule(
        rule,
        format!("/jcr:system/jcr:nodeTypes/{type_name}"),
        message.to_string(),
    )
}

/// The order the builder's copied `HashMap` of modified children iterates
/// the type names inserted in `stored_order` (§3.3, loop two).
pub(super) fn hash_order(stored_order: &[String]) -> Vec<String> {
    let mut modified: JavaHashMap<()> = JavaHashMap::new();
    for name in stored_order {
        modified.insert(name.clone(), ());
    }
    modified
        .copy_with(|()| ())
        .keys()
        .map(str::to_owned)
        .collect()
}

/// The order a `java.util.HashMap` whose keys were put in `sequence`
/// iterates them.
pub(super) fn java_order(sequence: &[String]) -> Vec<String> {
    let mut map: JavaHashMap<()> = JavaHashMap::new();
    for key in sequence {
        map.insert(key.clone(), ());
    }
    map.keys().map(str::to_owned).collect()
}

/// The registry being compiled.
pub(super) struct Compilation<'types> {
    /// Every type, by name.
    pub(super) types: &'types mut BTreeMap<String, MemoryNode>,
    /// The type names in the stored child-map order of `jcr:nodeTypes`.
    pub(super) stored_order: &'types [String],
    /// Each type's child names in its stored child-map order.
    pub(super) definition_orders: &'types BTreeMap<String, Vec<String>>,
    /// Each type's child-node definition lists, by list, with their keys in
    /// the order they were put.
    pub(super) insertions: &'types mut DefinitionOrders,
}

/// One type whose `mergeSupertypes` is in progress.
struct Frame {
    name: String,
    supertypes: Vec<String>,
    next: usize,
    declared_done: bool,
    /// The supertype being merged first, merged into this type when its
    /// own frame is done.
    pending: Option<String>,
}

impl Compilation<'_> {
    /// Runs the three loops.
    pub(super) fn apply(&mut self) -> EditResult<()> {
        for name in self.stored_order {
            self.validate_and_compile(name)?;
        }
        let order = hash_order(self.stored_order);
        for name in &order {
            self.merge_supertypes(name)?;
            self.ensure_nt_base(name);
        }
        for name in &order {
            let node_type = &self.types[name];
            let list = if node_type.boolean("jcr:isMixin") {
                MIXIN_SUBTYPES
            } else {
                PRIMARY_SUBTYPES
            };
            for supertype in node_type.names(SUPERTYPES) {
                if let Some(supertype) = self.types.get_mut(&supertype) {
                    supertype.add_name_to_list(list, name);
                }
            }
        }
        Ok(())
    }

    /// `validateAndCompileType`.
    fn validate_and_compile(&mut self, name: &str) -> EditResult<()> {
        let registered: Vec<String> = self.types.keys().cloned().collect();
        let order = self
            .definition_orders
            .get(name)
            .cloned()
            .unwrap_or_default();
        let Some(node_type) = self.types.get_mut(name) else {
            return Ok(());
        };
        let lists = self.insertions.entry(name.to_owned()).or_default();
        lists.clear();
        if node_type.name("jcr:nodeTypeName") != Some(name) {
            return Err(constraint(
                "NT-34",
                name,
                format!("CONSTRAINT 34: Unexpected node type name in {name}"),
            ));
        }
        node_type.set_name("jcr:primaryType", "rep:NodeType");
        node_type.remove(SUPERTYPES);
        for list in [
            PRIMARY_SUBTYPES,
            MANDATORY_PROPERTIES,
            MANDATORY_CHILD_NODES,
            PROTECTED_PROPERTIES,
            PROTECTED_CHILD_NODES,
            NAMED_SINGLE_VALUED,
        ] {
            node_type.set_names(list, Vec::new());
        }
        node_type.set_boolean(RESIDUAL_PROTECTED_PROPERTIES, false);
        node_type.set_boolean(RESIDUAL_PROTECTED_CHILD_NODES, false);
        for (container, _) in MERGED_SUBTREES {
            node_type.children.remove(container);
        }
        for child in order {
            let Some(definition) = node_type.children.get(&child).cloned() else {
                continue;
            };
            if child.starts_with("jcr:propertyDefinition") {
                compile_property(node_type, name, &definition, lists);
            } else if child.starts_with("jcr:childNodeDefinition") {
                compile_child(node_type, name, &definition, &registered, lists)?;
            }
        }
        Ok(())
    }

    /// Marks `name` as merging (`rep:supertypes = []`) and opens its frame.
    fn open(&mut self, name: &str) -> Frame {
        let node_type = self
            .types
            .get_mut(name)
            .unwrap_or_else(|| unreachable!("a frame is opened for registered types only"));
        node_type.set_names(SUPERTYPES, Vec::new());
        Frame {
            name: name.to_owned(),
            supertypes: node_type.names("jcr:supertypes"),
            next: 0,
            declared_done: false,
            pending: None,
        }
    }

    /// The next supertype `frame` merges: its declared ones in order, then
    /// `nt:base` for a primary type that does not have it yet.
    fn next_supertype(&self, frame: &mut Frame) -> Option<String> {
        if frame.next < frame.supertypes.len() {
            frame.next += 1;
            return Some(frame.supertypes[frame.next - 1].clone());
        }
        if frame.declared_done {
            return None;
        }
        frame.declared_done = true;
        let node_type = &self.types[&frame.name];
        let needs_base = !node_type.boolean("jcr:isMixin")
            && frame.name != "nt:base"
            && !node_type
                .names(SUPERTYPES)
                .iter()
                .any(|supertype| supertype == "nt:base");
        needs_base.then(|| "nt:base".to_owned())
    }

    /// `mergeSupertypes`, depth first, with an explicit stack.
    fn merge_supertypes(&mut self, name: &str) -> EditResult<()> {
        if self.types[name].has_property(SUPERTYPES) {
            return Ok(());
        }
        let mut stack = vec![self.open(name)];
        while let Some(mut frame) = stack.pop() {
            let Some(supertype) = self.next_supertype(&mut frame) else {
                if let Some(parent) = stack.last_mut()
                    && let Some(merged) = parent.pending.take()
                {
                    let parent_name = parent.name.clone();
                    self.merge_supertype(&parent_name, &merged);
                }
                continue;
            };
            if !self.types.contains_key(&supertype) {
                return Err(constraint(
                    "NT-35",
                    &frame.name,
                    format!("CONSTRAINT 35: Missing supertype {supertype}"),
                ));
            }
            if self.types[&supertype].has_property(SUPERTYPES) {
                self.merge_supertype(&frame.name, &supertype);
                stack.push(frame);
            } else {
                frame.pending = Some(supertype.clone());
                stack.push(frame);
                let opened = self.open(&supertype);
                stack.push(opened);
            }
        }
        Ok(())
    }

    /// `mergeSupertype(type, supertype)`.
    fn merge_supertype(&mut self, name: &str, supertype: &str) {
        let source = self.types[supertype].clone();
        let Some(target) = self.types.get_mut(name) else {
            return;
        };
        target.add_name_to_list(SUPERTYPES, supertype);
        for list in MERGED_LISTS {
            let mut merged = Vec::new();
            for value in target.names(list).into_iter().chain(source.names(list)) {
                if !merged.contains(&value) {
                    merged.push(value);
                }
            }
            target.set_names(list, merged);
        }
        for flag in [
            RESIDUAL_PROTECTED_PROPERTIES,
            RESIDUAL_PROTECTED_CHILD_NODES,
        ] {
            if source.boolean(flag) {
                target.set_boolean(flag, true);
            }
        }
        for (container, depth) in MERGED_SUBTREES {
            merge_subtree(target, &source, container, depth);
        }
        // `mergeSubtree` copies a list the type lacks from the supertype's
        // iteration and adds the keys it lacks in that order: either way,
        // the supertype's missing keys go in after the type's own.
        let source_lists = self.insertions.get(supertype).cloned().unwrap_or_default();
        let target_lists = self.insertions.entry(name.to_owned()).or_default();
        for (list, sequence) in source_lists {
            let target_sequence = target_lists.entry(list).or_default();
            for key in java_order(&sequence) {
                if !target_sequence.contains(&key) {
                    target_sequence.push(key);
                }
            }
        }
    }

    /// `ensureNtBase`.
    fn ensure_nt_base(&mut self, name: &str) {
        let node_type = &self.types[name];
        if node_type.boolean("jcr:isMixin") || name == "nt:base" {
            return;
        }
        let mut supertypes = node_type.names("jcr:supertypes");
        let append = if node_type.has_property("jcr:supertypes") {
            supertypes.iter().all(|supertype| {
                self.types
                    .get(supertype)
                    .is_some_and(|supertype| supertype.boolean("jcr:isMixin"))
            })
        } else {
            true
        };
        if append {
            supertypes.push("nt:base".to_owned());
            if let Some(node_type) = self.types.get_mut(name) {
                node_type.set_names("jcr:supertypes", supertypes);
            }
        }
    }
}

/// `mergeSubtree`: what `target` lacks of `source`'s child `name` is
/// copied, descending `depth` levels into what both have.
fn merge_subtree(target: &mut MemoryNode, source: &MemoryNode, name: &str, depth: u32) {
    let Some(source_child) = source.children.get(name) else {
        return;
    };
    match target.children.get_mut(name) {
        None => {
            target
                .children
                .insert(name.to_owned(), source_child.clone());
        }
        Some(target_child) if depth > 0 => {
            for grandchild in source_child.children.keys() {
                merge_subtree(target_child, source_child, grandchild, depth - 1);
            }
        }
        Some(_) => {}
    }
}

/// `jcr:primaryType`, `jcr:mixinTypes` and `jcr:uuid` are stored under
/// escaped names.
fn escaped(name: &str) -> &str {
    match name {
        "jcr:primaryType" => "rep:primaryType",
        "jcr:mixinTypes" => "rep:mixinTypes",
        "jcr:uuid" => "rep:uuid",
        other => other,
    }
}

/// `validateAndCompilePropertyDefinition`.
fn compile_property(
    node_type: &mut MemoryNode,
    type_name: &str,
    definition: &MemoryNode,
    lists: &mut BTreeMap<String, Vec<String>>,
) {
    let name = definition.name("jcr:name").map(str::to_owned);
    let protected = definition.boolean("jcr:protected");
    let multiple = definition.boolean("jcr:multiple");
    if let Some(name) = &name {
        if definition.boolean("jcr:mandatory") {
            node_type.add_name_to_list(MANDATORY_PROPERTIES, name);
        }
        if protected {
            node_type.add_name_to_list(PROTECTED_PROPERTIES, name);
        }
    } else if protected {
        node_type.set_boolean(RESIDUAL_PROTECTED_PROPERTIES, true);
    }
    let required = definition
        .string("jcr:requiredType")
        .unwrap_or("UNDEFINED")
        .to_owned();
    let key = match (multiple, required.as_str()) {
        (true, "BINARY") => "BINARIES".to_owned(),
        (true, _) => format!("{required}S"),
        (false, _) => {
            if let Some(name) = &name {
                node_type.add_name_to_list(NAMED_SINGLE_VALUED, name);
            }
            required
        }
    };
    let list = match &name {
        Some(name) => named_properties_list(escaped(name)),
        None => RESIDUAL_PROPERTIES_LIST.to_owned(),
    };
    let sequence = lists.entry(list).or_default();
    if !sequence.contains(&key) {
        sequence.push(key.clone());
    }
    let container = match &name {
        Some(name) => {
            let named = node_type.child(NAMED_PROPERTIES);
            named.set_name("jcr:primaryType", "rep:NamedPropertyDefinitions");
            named.child(escaped(name))
        }
        None => node_type.child(RESIDUAL_PROPERTIES),
    };
    container.set_name("jcr:primaryType", "rep:PropertyDefinitions");
    let mut compiled = definition.clone();
    compiled.set_name("jcr:primaryType", "rep:PropertyDefinition");
    compiled.set_name("rep:declaringNodeType", type_name);
    container.children.insert(key, compiled);
}

/// `validateAndCompileChildNodeDefinition`.
fn compile_child(
    node_type: &mut MemoryNode,
    type_name: &str,
    definition: &MemoryNode,
    registered: &[String],
    lists: &mut BTreeMap<String, Vec<String>>,
) -> EditResult<()> {
    let name = definition.name("jcr:name").map(str::to_owned);
    let protected = definition.boolean("jcr:protected");
    if let Some(name) = &name {
        if definition.boolean("jcr:mandatory") {
            node_type.add_name_to_list(MANDATORY_CHILD_NODES, name);
        }
        if protected {
            node_type.add_name_to_list(PROTECTED_CHILD_NODES, name);
        }
    } else if protected {
        node_type.set_boolean(RESIDUAL_PROTECTED_CHILD_NODES, true);
    }
    let list = match &name {
        Some(name) => named_children_list(name),
        None => RESIDUAL_CHILDREN_LIST.to_owned(),
    };
    let container = match &name {
        Some(name) => {
            let named = node_type.child(NAMED_CHILDREN);
            named.set_name("jcr:primaryType", "rep:NamedChildNodeDefinitions");
            named.child(name)
        }
        None => node_type.child(RESIDUAL_CHILDREN),
    };
    container.set_name("jcr:primaryType", "rep:ChildNodeDefinitions");
    let sequence = lists.entry(list).or_default();
    for required in definition.names("jcr:requiredPrimaryTypes") {
        if !registered.contains(&required) {
            return Err(constraint(
                "NT-33",
                type_name,
                format!("Constraint 33: Unknown required primary type {required}"),
            ));
        }
        if !container.children.contains_key(&required) {
            let mut compiled = definition.clone();
            compiled.set_name("jcr:primaryType", "rep:ChildNodeDefinition");
            compiled.set_name("rep:declaringNodeType", type_name);
            container.children.insert(required.clone(), compiled);
            sequence.push(required);
        }
    }
    Ok(())
}
