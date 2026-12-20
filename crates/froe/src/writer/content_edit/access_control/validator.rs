//! The commit's access-control validators (`write-access-control.md` §2.7,
//! §4.4): `AccessControlValidator` (codes 1–13) and the principal-based
//! `PolicyValidator` (codes 30–39, constraint 21), over every added or
//! changed visible node of the commit's diff — every node of an added
//! subtree included, no deleted one.
//!
//! Each failure is refused by **R-ac-validator**, its details led by the
//! code Oak renders (`OakAccessControl0006`, `OakConstraint0021`). Per
//! node the principal-based validator runs first, as the composite
//! configuration orders it (ranking 500 before 100).

use crate::content::node::NodeState;
use crate::segment::RecordIdentifier;
use crate::writer::content_edit::model::ContentPath;
use crate::writer::content_edit::node_types::NodeTypeRegistry;
use crate::writer::content_edit::problem::{EditError, EditResult};
use crate::writer::content_edit::tree::CHILD_ORDER;

use super::diff::{Descend, DiffNode, walk};
use super::policies::defines_access_control_content;
use super::privileges::{PrivilegeBits, Privileges};
use super::restrictions::{self, PolicyLevel, Restrictions};
use super::{
    ACCESS_CONTROL_TYPES, ACCESS_CONTROLLABLE, ACL_TYPE, DENY_TYPE, EFFECTIVE_PATH, GRANT_TYPE,
    Item, POLICY, PRINCIPAL_BASED_MIXIN, PRINCIPAL_ENTRY_TYPE, PRINCIPAL_NAME, PRINCIPAL_POLICY,
    PRINCIPAL_POLICY_TYPE, PRIVILEGES, REPOSITORY_ACCESS_CONTROLLABLE, REPOSITORY_POLICY,
    RESTRICTIONS, RESTRICTIONS_TYPE,
};

/// The node-type store, which `PolicyValidator` does not enter.
const NODE_TYPES: &str = "/jcr:system/jcr:nodeTypes";

/// A failure with Oak's `AccessControl` code.
fn violation(code: u32, path: &ContentPath, message: impl std::fmt::Display) -> EditError {
    EditError::rule(
        "R-ac-validator",
        path.as_str(),
        format!("OakAccessControl{code:04}: {message}"),
    )
}

/// The validators' state over one commit.
struct Validators<'state, 'provider> {
    /// The after state's registry, for `TypePredicate`s.
    registry: NodeTypeRegistry<'provider>,
    /// The before state's privileges, for the privilege checks.
    privileges: Privileges,
    after_root: &'state NodeState<'provider>,
}

/// A depth-first walk returns to the same parent after each child subtree.
/// Keep one decoded parent per active depth, including across those returns.
/// A record identity match is required even at the same depth. Only the
/// node types and a principal entry's effective path are consulted on a
/// parent. Drop unrelated property values before retaining an ancestor.
#[derive(Default)]
struct Parents(Vec<Option<(RecordIdentifier, Item)>>);

impl Parents {
    fn get(&mut self, path: &ContentPath, state: &NodeState<'_>) -> EditResult<&Item> {
        let depth = path.segments().count();
        self.0.resize_with(depth + 1, || None);
        let slot = &mut self.0[depth];
        let record = state.record_identifier();
        if slot.as_ref().is_none_or(|(cached, _)| *cached != record) {
            // Still decode every slot on first use, preserving read failures
            // and their order, including those in a hidden :childOrder.
            let mut item = Item::of_state(state)?;
            item.properties.retain(|(name, _)| name == EFFECTIVE_PATH);
            item.properties.shrink_to_fit();
            *slot = Some((record, item));
        }
        Ok(&slot.as_ref().expect("parent installed above").1)
    }
}

/// Runs both validators over the diff from `before_root` to
/// `after_root`.
pub(crate) fn validate(before_root: NodeState<'_>, after_root: NodeState<'_>) -> EditResult<()> {
    let validators = Validators {
        registry: NodeTypeRegistry::new(&after_root)?,
        privileges: Privileges::of_root(&before_root)?,
        after_root: &after_root,
    };
    let mut parents = Parents::default();
    walk(before_root, after_root, |node| {
        let Some(after) = &node.after else {
            return Ok(Descend::Skip);
        };
        if !node.path.is_root() {
            validators.check(node, after, &mut parents)?;
        }
        Ok(Descend::Into)
    })
}

impl Validators<'_, '_> {
    fn check(
        &self,
        node: &DiffNode<'_>,
        after: &NodeState<'_>,
        parents: &mut Parents,
    ) -> EditResult<()> {
        let path = &node.path;
        let (Some(parent_path), Some(name)) = (path.parent(), path.name()) else {
            return Ok(());
        };
        let parent_state =
            crate::writer::content_edit::snapshot::node_at(*self.after_root, &parent_path)?
                .ok_or_else(|| violation(7, path, "the parent of a changed node is missing"))?;
        let parent = parents.get(&parent_path, &parent_state)?;
        let item = Item::of_state(after)?;
        let before = match &node.before {
            Some(before) => Some(Item::of_state(before)?),
            None => None,
        };
        let in_node_types = path.as_str() == NODE_TYPES
            || path
                .as_str()
                .strip_prefix(NODE_TYPES)
                .is_some_and(|rest| rest.starts_with('/'));
        if !in_node_types {
            self.check_principal_policy(path, name, parent, &parent_path, &item, before.as_ref())?;
        }
        Self::check_mixins(path, &item, before.as_ref())?;
        self.check_tree(path, name, parent, &parent_path, &item, after)
    }

    /// `PolicyValidator` for one added or changed node (§4.4).
    fn check_principal_policy(
        &self,
        path: &ContentPath,
        name: &str,
        parent: &Item,
        parent_path: &ContentPath,
        item: &Item,
        before: Option<&Item>,
    ) -> EditResult<()> {
        let before_primary = before.and_then(|before| before.primary_type.as_deref());
        let after_primary = item.primary_type.as_deref();
        if before_primary.is_none()
            && after_primary == Some(PRINCIPAL_POLICY_TYPE)
            && name != PRINCIPAL_POLICY
        {
            return Err(violation(
                30,
                path,
                format!(
                    "NodeType {PRINCIPAL_POLICY_TYPE} may only be used with name {PRINCIPAL_POLICY}"
                ),
            ));
        }
        if before_primary.is_some()
            && before_primary != after_primary
            && (before_primary == Some(PRINCIPAL_POLICY_TYPE)
                || after_primary == Some(PRINCIPAL_POLICY_TYPE))
        {
            return Err(violation(
                31,
                path,
                format!("Attempt to change primary type from/to {PRINCIPAL_POLICY_TYPE}"),
            ));
        }
        if name == PRINCIPAL_POLICY {
            if after_primary != Some(PRINCIPAL_POLICY_TYPE) {
                return Err(violation(
                    32,
                    path,
                    format!("{PRINCIPAL_POLICY} must be of type {PRINCIPAL_POLICY_TYPE}"),
                ));
            }
            if !parent.is_of_type(&self.registry, PRINCIPAL_BASED_MIXIN)? {
                return Err(violation(
                    33,
                    path,
                    format!("Parent node not of mixin type {PRINCIPAL_BASED_MIXIN}"),
                ));
            }
        } else if name == RESTRICTIONS {
            Self::check_principal_restrictions(path, parent, parent_path, item)?;
        } else if after_primary == Some(PRINCIPAL_ENTRY_TYPE) {
            self.check_principal_entry(path, parent_path, item)?;
        }
        Ok(())
    }

    /// A `rep:restrictions` node anywhere: typed `rep:Restrictions`, valid
    /// for its principal entry, or under other access-control content.
    fn check_principal_restrictions(
        path: &ContentPath,
        parent: &Item,
        parent_path: &ContentPath,
        item: &Item,
    ) -> EditResult<()> {
        if !item.is_primary(RESTRICTIONS_TYPE) {
            return Err(violation(
                34,
                path,
                format!("{RESTRICTIONS} must be of type {RESTRICTIONS_TYPE}"),
            ));
        }
        if parent.is_primary(PRINCIPAL_ENTRY_TYPE) {
            let effective = parent.text(EFFECTIVE_PATH).unwrap_or_default();
            let level = if effective.is_empty() {
                PolicyLevel::Repository
            } else {
                PolicyLevel::Node
            };
            restrictions::validate(level, &item.properties)
                .map_err(|message| violation(35, path, message))?;
        } else if !defines_access_control_content(parent_path, parent) {
            return Err(violation(
                2,
                path,
                format!("Access control entry node expected at {parent_path}"),
            ));
        }
        Ok(())
    }

    /// A `rep:PrincipalEntry`: under a principal policy, with an effective
    /// path and valid privileges.
    fn check_principal_entry(
        &self,
        path: &ContentPath,
        parent_path: &ContentPath,
        item: &Item,
    ) -> EditResult<()> {
        if parent_path.name() != Some(PRINCIPAL_POLICY) {
            return Err(violation(
                36,
                path,
                format!("Isolated entry of principal policy at {path}"),
            ));
        }
        if item.text(EFFECTIVE_PATH).is_none() {
            return Err(EditError::rule(
                "R-ac-validator",
                path.as_str(),
                format!("OakConstraint0021: Missing mandatory {EFFECTIVE_PATH} property at {path}"),
            ));
        }
        let names = item.texts(PRIVILEGES);
        if names.is_empty() {
            return Err(violation(37, path, "Empty rep:privileges property"));
        }
        for privilege in &names {
            match self.privileges.definition(privilege) {
                None => {
                    return Err(violation(
                        39,
                        path,
                        format!("Invalid privilege {privilege}"),
                    ));
                }
                Some(definition) if definition.is_abstract => {
                    return Err(violation(
                        38,
                        path,
                        format!("Abstract privilege {privilege}"),
                    ));
                }
                Some(_) => {}
            }
        }
        Ok(())
    }

    /// `AccessControlValidator`'s mixin check (code 12): a non-root node
    /// whose added or changed `jcr:mixinTypes` holds
    /// `rep:RepoAccessControllable`.
    fn check_mixins(path: &ContentPath, item: &Item, before: Option<&Item>) -> EditResult<()> {
        let changed = before.is_none_or(|before| before.mixins != item.mixins);
        if changed
            && !path.is_root()
            && item
                .mixins
                .iter()
                .any(|mixin| mixin == REPOSITORY_ACCESS_CONTROLLABLE)
        {
            return Err(violation(
                12,
                path,
                format!("Only root can store repository level policies ({path})"),
            ));
        }
        Ok(())
    }

    /// `checkValidTree`: an ACL, an entry, or a restrictions node.
    fn check_tree(
        &self,
        path: &ContentPath,
        name: &str,
        parent: &Item,
        parent_path: &ContentPath,
        item: &Item,
        after: &NodeState<'_>,
    ) -> EditResult<()> {
        if item.is_primary(ACL_TYPE) {
            self.check_policy(path, name, parent, parent_path, after)
        } else if is_entry(item) {
            self.check_entry(path, parent, parent_path, item)
        } else if item.is_primary(RESTRICTIONS_TYPE) {
            if !is_entry(parent) && !defines_access_control_content(parent_path, parent) {
                return Err(violation(
                    2,
                    path,
                    format!("Access control entry node expected at {parent_path}"),
                ));
            }
            if is_entry(parent) {
                let level = acl_level(&parent_path.parent().unwrap_or_else(ContentPath::root));
                restrictions::validate(level, &item.properties)
                    .map_err(|message| violation(1, parent_path, message))?;
            }
            Ok(())
        } else {
            Ok(())
        }
    }

    /// `checkValidPolicy`: codes 5, 6, 12, 3, 4, 13 in Oak's order.
    fn check_policy(
        &self,
        path: &ContentPath,
        name: &str,
        parent: &Item,
        parent_path: &ContentPath,
        after: &NodeState<'_>,
    ) -> EditResult<()> {
        let mixin = if name == REPOSITORY_POLICY {
            REPOSITORY_ACCESS_CONTROLLABLE
        } else {
            ACCESS_CONTROLLABLE
        };
        let parent_primary = parent.primary_type.as_deref().unwrap_or("");
        if ACCESS_CONTROL_TYPES.contains(&parent_primary) {
            return Err(violation(
                5,
                path,
                format!("Access control policy within access control content ({parent_path})"),
            ));
        }
        if !parent.is_of_type(&self.registry, mixin)? {
            return Err(violation(
                6,
                path,
                format!("Isolated policy node ({parent_path}). Parent is not of type {mixin}"),
            ));
        }
        if name == REPOSITORY_POLICY && !parent_path.is_root() {
            return Err(violation(
                12,
                path,
                format!("Only root can store repository level policies ({parent_path})"),
            ));
        }
        let valid_name = name == POLICY || (parent_path.is_root() && name == REPOSITORY_POLICY);
        if !valid_name {
            return Err(violation(3, path, format!("Invalid policy name {name}")));
        }
        if after.property(CHILD_ORDER)?.is_none() {
            return Err(violation(
                4,
                path,
                "Invalid policy node: Order of children is not stable.",
            ));
        }
        self.check_duplicates(path, after)
    }

    /// Code 13: two entries of one ACL equal as `ValidationEntry`.
    fn check_duplicates(&self, path: &ContentPath, acl: &NodeState<'_>) -> EditResult<()> {
        let level = acl_level(path);
        let mut seen: Vec<(String, bool, PrivilegeBits, Restrictions)> = Vec::new();
        for (name, child) in acl.child_node_entries()? {
            if name.starts_with(':') {
                continue;
            }
            let entry = Item::of_state(&child)?;
            if !is_entry(&entry) {
                continue;
            }
            let restriction_properties = match child.child_node(RESTRICTIONS)? {
                Some(restrictions_node) => Item::of_state(&restrictions_node)?.properties,
                None => entry.properties.clone(),
            };
            let restrictions = restrictions::read(level, &restriction_properties);
            let names = entry.texts(PRIVILEGES);
            let key = (
                entry.text(PRINCIPAL_NAME).unwrap_or_default(),
                entry.is_primary(GRANT_TYPE),
                self.privileges.bits(names.iter().map(String::as_str)),
                restrictions,
            );
            if seen.contains(&key) {
                return Err(violation(
                    13,
                    path,
                    format!(
                        "Duplicate ACE '{}' found in policy",
                        path.stored_child(&name)
                    ),
                ));
            }
            seen.push(key);
        }
        Ok(())
    }

    /// `checkValidAccessControlEntry`: codes 7, 8, 9, 10, 11, 1.
    fn check_entry(
        &self,
        path: &ContentPath,
        parent: &Item,
        parent_path: &ContentPath,
        item: &Item,
    ) -> EditResult<()> {
        if !parent.is_primary(ACL_TYPE) {
            return Err(violation(
                7,
                path,
                format!("Isolated access control entry at {path}"),
            ));
        }
        if item.text(PRINCIPAL_NAME).is_none_or(|name| name.is_empty()) {
            return Err(violation(
                8,
                path,
                format!("Missing principal name at {path}"),
            ));
        }
        let names = item.texts(PRIVILEGES);
        if names.is_empty() {
            return Err(violation(9, path, "Missing privileges."));
        }
        for privilege in &names {
            match self.privileges.definition(privilege) {
                None => {
                    return Err(violation(
                        10,
                        path,
                        format!("Invalid privilege {privilege}"),
                    ));
                }
                Some(definition) if definition.is_abstract => {
                    return Err(violation(
                        11,
                        path,
                        format!("Abstract privilege {privilege}"),
                    ));
                }
                Some(_) => {}
            }
        }
        let restrictions_path = path.stored_child(RESTRICTIONS);
        let restriction_properties = match crate::writer::content_edit::snapshot::node_at(
            *self.after_root,
            &restrictions_path,
        )? {
            Some(child) => Item::of_state(&child)?.properties,
            None => item.properties.clone(),
        };
        restrictions::validate(acl_level(parent_path), &restriction_properties)
            .map_err(|message| violation(1, path, message))
    }
}

/// `isAccessControlEntry`: primary type exactly `rep:GrantACE` or
/// `rep:DenyACE`.
fn is_entry(item: &Item) -> bool {
    item.is_primary(GRANT_TYPE) || item.is_primary(DENY_TYPE)
}

/// The level of the policy an ACL path names: the repository for
/// `rep:repoPolicy`.
fn acl_level(acl_path: &ContentPath) -> PolicyLevel {
    if acl_path.name() == Some(REPOSITORY_POLICY) {
        PolicyLevel::Repository
    } else {
        PolicyLevel::Node
    }
}
