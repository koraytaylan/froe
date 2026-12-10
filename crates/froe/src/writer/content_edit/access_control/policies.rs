//! Node-based policies through the session (`write-access-control.md`
//! §2.3–§2.6, §5.2): the prologue **P(path)** — `getPolicies`, else
//! `getApplicablePolicies` — the list's edit, and `setPolicy` or
//! `removePolicy` on the session's root.
//!
//! `setPolicy` rewrites the whole ACL from its read form: entries the read
//! skipped are dropped, unknown privilege names vanish, `rep:privileges`
//! is re-derived in Java `HashSet` order, deprecated restriction
//! properties on an entry move into its `rep:restrictions` child, and each
//! entry is renamed by its position (`allow`, `deny1`, `allow2`, …).

use crate::content::node::NodeState;
use crate::writer::content_edit::model::{
    AccessControlEntry, ContentPath, PolicyAction, TypedProperty, TypedValue,
};
use crate::writer::content_edit::problem::EditResult;
use crate::writer::content_edit::tree::access_control::PolicyNode;
use crate::writer::content_edit::tree::{CHILD_ORDER, EditTree, names_property};

use super::entries::{Entry, add_entry, order_before, remove_entry};
use super::privileges::{PrivilegeBits, Privileges};
use super::restrictions::{self, PolicyLevel, Restrictions};
use super::{
    ACCESS_CONTROL_TYPES, ACCESS_CONTROLLABLE, ACE_TYPE, ACL_TYPE, DENY_TYPE, GRANT_TYPE, Item,
    POLICY, PRINCIPAL_ENTRY_TYPE, PRINCIPAL_NAME, PRINCIPAL_POLICY, PRINCIPAL_POLICY_TYPE,
    PRIVILEGES, REPOSITORY_ACCESS_CONTROLLABLE, REPOSITORY_POLICY, RESTRICTIONS, RESTRICTIONS_TYPE,
    api_refusal, path_text, refusal,
};

/// Where a node-based policy lives: the access-controlled node, its mixin
/// and the ACL's name (`Util.getMixinName`, `Util.getAclName`).
struct Target {
    /// The path the call names; `None` for the repository level.
    named: Option<ContentPath>,
    node: ContentPath,
    mixin: &'static str,
    acl_name: &'static str,
    level: PolicyLevel,
}

impl Target {
    fn of(path: Option<&ContentPath>) -> Self {
        match path {
            Some(path) => Self {
                named: Some(path.clone()),
                node: path.clone(),
                mixin: ACCESS_CONTROLLABLE,
                acl_name: POLICY,
                level: PolicyLevel::Node,
            },
            None => Self {
                named: None,
                node: ContentPath::root(),
                mixin: REPOSITORY_ACCESS_CONTROLLABLE,
                acl_name: REPOSITORY_POLICY,
                level: PolicyLevel::Repository,
            },
        }
    }

    fn acl_path(&self) -> ContentPath {
        self.node.stored_child(self.acl_name)
    }

    fn text(&self) -> String {
        path_text(self.named.as_ref())
    }
}

/// The policy P(path) yields.
struct Policy {
    /// Whether it is stored (`getPolicies`) rather than applicable.
    exists: bool,
    entries: Vec<Entry>,
}

/// A client's access-control operation: the manager resolves each stored
/// entry's principal as it reads the policy, and the client each
/// principal it adds — `PrincipalManager.getPrincipal`, a query, which
/// flushes pending changes (`write-user-management.md` §2.3) — before
/// [`edit_policy`] writes.
pub(crate) fn edit_policy_as_client(
    tree: &mut EditTree<'_>,
    path: Option<&ContentPath>,
    action: &PolicyAction,
) -> EditResult<()> {
    let target = Target::of(path);
    let privileges = session_privileges(tree)?;
    let policy = read_policy(tree, &target, &privileges)?;
    let adds = match action {
        PolicyAction::AddEntry(_) => true,
        PolicyAction::SetEntries(entries) => !entries.is_empty(),
        _ => false,
    };
    if (policy.exists && !policy.entries.is_empty()) || adds {
        tree.query()?;
    }
    edit_policy(tree, path, action)
}

/// One access-control operation on the node-based policy at `path`.
pub(crate) fn edit_policy(
    tree: &mut EditTree<'_>,
    path: Option<&ContentPath>,
    action: &PolicyAction,
) -> EditResult<()> {
    let target = Target::of(path);
    let privileges = session_privileges(tree)?;
    let mut policy = read_policy(tree, &target, &privileges)?;
    match action {
        PolicyAction::AddEntry(entry) => {
            let entry = resolve_entry(&privileges, &target, entry)?;
            add_entry(&mut policy.entries, entry);
        }
        PolicyAction::RemoveEntry(entry) => {
            let entry = resolve_entry(&privileges, &target, entry)?;
            remove_entry(&mut policy.entries, &entry)
                .map_err(|details| api_refusal(target.text(), details))?;
        }
        PolicyAction::OrderEntry { entry, before } => {
            let entry = resolve_entry(&privileges, &target, entry)?;
            let before = match before {
                Some(before) => Some(resolve_entry(&privileges, &target, before)?),
                None => None,
            };
            order_before(&mut policy.entries, &entry, before.as_ref())
                .map_err(|details| api_refusal(target.text(), details))?;
        }
        PolicyAction::SetEntries(entries) => {
            policy.entries.clear();
            for entry in entries {
                let entry = resolve_entry(&privileges, &target, entry)?;
                add_entry(&mut policy.entries, entry);
            }
        }
        PolicyAction::RemovePolicy => {
            if !policy.exists {
                return Err(api_refusal(
                    target.text(),
                    format!(
                        "AccessControlException: No policy to remove at {}",
                        target.text()
                    ),
                ));
            }
            return tree.remove_policy_node(&target.acl_path());
        }
    }
    set_policy(tree, &target, &privileges, &policy.entries)
}

/// The privilege registry the session's manager reads.
pub(crate) fn session_privileges(tree: &EditTree<'_>) -> EditResult<Privileges> {
    Ok(Privileges::of_root(&NodeState::new(
        tree.provider(),
        tree.base_root(),
    ))?)
}

/// `AbstractAccessControlManager.getTree(path, …, checkAcContent)`: the
/// node must exist and must not itself be access-control content.
pub(crate) fn check_target_node(
    tree: &EditTree<'_>,
    path: &ContentPath,
    named: &str,
) -> EditResult<Item> {
    let Some(item) = tree.item(path)? else {
        return Err(api_refusal(
            named,
            format!("PathNotFoundException: {named}"),
        ));
    };
    if defines_access_control_content(path, &item) {
        return Err(api_refusal(
            named,
            format!("AccessControlException: Tree {named} defines access control content."),
        ));
    }
    Ok(item)
}

/// Whether the composite authorization context defines the node: an
/// access-control or permission-store type, or a principal-based name or
/// type (§2.3).
pub(crate) fn defines_access_control_content(path: &ContentPath, item: &Item) -> bool {
    let primary = item.primary_type.as_deref().unwrap_or("");
    ACCESS_CONTROL_TYPES.contains(&primary)
        || matches!(
            primary,
            "rep:Permissions"
                | "rep:PermissionStore"
                | PRINCIPAL_POLICY_TYPE
                | PRINCIPAL_ENTRY_TYPE
                | RESTRICTIONS_TYPE
        )
        || matches!(path.name(), Some(PRINCIPAL_POLICY | RESTRICTIONS))
}

/// P(path): the stored policy, else an applicable empty one, else
/// **R-ac-not-controllable**.
fn read_policy(
    tree: &EditTree<'_>,
    target: &Target,
    privileges: &Privileges,
) -> EditResult<Policy> {
    let node = check_target_node(tree, &target.node, &target.text())?;
    let controllable = node.is_of_type(tree.registry(), target.mixin)?;
    let acl_path = target.acl_path();
    let has_acl = tree.exists(&acl_path)?;
    if controllable && has_acl {
        return Ok(Policy {
            exists: true,
            entries: read_entries(tree, &acl_path, target.level, privileges)?,
        });
    }
    if has_acl {
        return Err(refusal(
            "R-ac-not-controllable",
            target.text(),
            format!(
                "Colliding policy child without node type {}: no policy to edit",
                target.mixin
            ),
        ));
    }
    if tree
        .registry()
        .get(target.mixin)?
        .is_none_or(|mixin| !mixin.is_mixin || mixin.is_abstract)
    {
        return Err(refusal(
            "R-ac-not-controllable",
            target.text(),
            format!(
                "the mixin {} is not registered: no applicable policy",
                target.mixin
            ),
        ));
    }
    Ok(Policy {
        exists: false,
        entries: Vec::new(),
    })
}

/// `createACL`'s entries (§2.3): each child of type `rep:ACE` in
/// `getChildren()` order whose restrictions validate.
fn read_entries(
    tree: &EditTree<'_>,
    acl_path: &ContentPath,
    level: PolicyLevel,
    privileges: &Privileges,
) -> EditResult<Vec<Entry>> {
    let mut entries = Vec::new();
    for name in tree.visible_child_names(acl_path)? {
        let path = acl_path.stored_child(&name);
        let Some(ace) = tree.item(&path)? else {
            continue;
        };
        if !ace.is_of_type(tree.registry(), ACE_TYPE)? {
            continue;
        }
        let restriction_properties = match tree.item(&path.stored_child(RESTRICTIONS))? {
            Some(child) => child.properties,
            None => ace.properties.clone(),
        };
        if restrictions::validate(level, &restriction_properties).is_err() {
            continue;
        }
        let Some(principal) = ace.text(PRINCIPAL_NAME) else {
            return Err(api_refusal(
                path.as_str(),
                "the entry has no rep:principalName: Oak cannot read the policy",
            ));
        };
        let names = ace.texts(PRIVILEGES);
        entries.push(Entry {
            principal,
            allow: ace.is_primary(GRANT_TYPE),
            bits: privileges.bits(names.iter().map(String::as_str)),
            restrictions: restrictions::read(level, &restriction_properties),
        });
    }
    Ok(entries)
}

/// `privilegeFromName` for each name, then `addEntry`'s checks: at least
/// one privilege, none abstract. Returns the bits.
pub(crate) fn resolve_privileges(
    privileges: &Privileges,
    names: &[String],
    path: &str,
) -> EditResult<PrivilegeBits> {
    if names.is_empty() {
        return Err(api_refusal(
            path,
            "AccessControlException: Privileges may not be null nor an empty array",
        ));
    }
    for name in names {
        let Some(definition) = privileges.definition(name) else {
            return Err(api_refusal(
                path,
                format!("AccessControlException: Unknown privilege {name}"),
            ));
        };
        if definition.is_abstract {
            return Err(api_refusal(
                path,
                format!("AccessControlException: Privilege {name} is abstract."),
            ));
        }
    }
    Ok(privileges.bits(names.iter().map(String::as_str)))
}

/// `createRestriction` for each given restriction.
pub(crate) fn resolve_restrictions(
    level: PolicyLevel,
    given: &[(String, TypedProperty)],
    path: &str,
) -> EditResult<Restrictions> {
    let mut resolved = Restrictions::new();
    for (name, property) in given {
        let stored = restrictions::create(level, name, property)
            .map_err(|details| api_refusal(path, format!("AccessControlException: {details}")))?;
        resolved.insert(name.clone(), stored);
    }
    Ok(resolved)
}

/// The list entry an operation describes, as `addEntry` builds it.
fn resolve_entry(
    privileges: &Privileges,
    target: &Target,
    entry: &AccessControlEntry,
) -> EditResult<Entry> {
    let path = target.text();
    if entry.principal.is_empty() {
        return Err(api_refusal(
            &path,
            "AccessControlException: Invalid principal: the name is empty",
        ));
    }
    Ok(Entry {
        principal: entry.principal.clone(),
        allow: entry.allow,
        bits: resolve_privileges(privileges, &entry.privileges, &path)?,
        restrictions: resolve_restrictions(target.level, &entry.restrictions, &path)?,
    })
}

/// `setPolicy` → `setNodeBasedAcl` (§2.5): the mixin appended unless the
/// node has it, the ACL created or kept, and every entry written anew.
fn set_policy(
    tree: &mut EditTree<'_>,
    target: &Target,
    privileges: &Privileges,
    entries: &[Entry],
) -> EditResult<()> {
    if !tree.is_node_of_type(&target.node, target.mixin)? {
        tree.append_mixin_raw(&target.node, target.mixin)?;
    }
    let names: Vec<String> = entries
        .iter()
        .enumerate()
        .map(|(index, entry)| entry_name(entry.allow, index))
        .collect();
    let children = entries
        .iter()
        .zip(&names)
        .map(|(entry, name)| (name.clone(), entry_node(entry, privileges)))
        .collect();
    let acl = PolicyNode {
        primary_type: ACL_TYPE.to_owned(),
        properties: vec![(CHILD_ORDER.to_owned(), names_property(names))],
        children,
    };
    tree.write_acl(&target.node, target.acl_name, &acl)
}

/// `Util.generateAceName`: `allow`/`deny` for the first entry, then the
/// kind followed by the entry's position in the whole list.
fn entry_name(allow: bool, index: usize) -> String {
    let kind = if allow { "allow" } else { "deny" };
    if index == 0 {
        kind.to_owned()
    } else {
        format!("{kind}{index}")
    }
}

/// One entry as `setNodeBasedAcl` writes it.
fn entry_node(entry: &Entry, privileges: &Privileges) -> PolicyNode {
    PolicyNode {
        primary_type: if entry.allow { GRANT_TYPE } else { DENY_TYPE }.to_owned(),
        properties: vec![
            (
                PRINCIPAL_NAME.to_owned(),
                TypedProperty::single(TypedValue::String(entry.principal.clone())),
            ),
            (
                PRIVILEGES.to_owned(),
                names_property(privileges.names(&entry.bits)),
            ),
        ],
        children: restrictions_child(&entry.restrictions),
    }
}

/// `writeRestrictions`: a `rep:restrictions` child holding each
/// restriction's property, when there are any.
pub(crate) fn restrictions_child(restrictions: &Restrictions) -> Vec<(String, PolicyNode)> {
    if restrictions.is_empty() {
        return Vec::new();
    }
    vec![(
        RESTRICTIONS.to_owned(),
        PolicyNode {
            primary_type: RESTRICTIONS_TYPE.to_owned(),
            properties: restrictions
                .iter()
                .map(|(name, property)| (name.clone(), property.clone()))
                .collect(),
            children: Vec::new(),
        },
    )]
}

/// A `STRING` property, for the writers.
pub(crate) fn string_property(text: &str) -> TypedProperty {
    TypedProperty::single(TypedValue::String(text.to_owned()))
}

/// A `PATH` property holding `text` verbatim, the empty path included.
pub(crate) fn path_property(text: &str) -> TypedProperty {
    TypedProperty::single(TypedValue::Path(text.to_owned()))
}
