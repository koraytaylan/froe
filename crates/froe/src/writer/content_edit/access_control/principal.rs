//! Principal-based policies through the session (`write-access-control.md`
//! §4): the prologue **Q(principal)** — the system user at or below
//! `/home/users/system/sling` whose principal this is — and
//! `PrincipalBasedAccessControlManager.setPolicy`/`removePolicy` on its
//! node. Entries are allow-only, carry their effective path, and are never
//! merged; there is no permission store.

use crate::writer::content_edit::model::{
    ContentPath, PrincipalEntry, PrincipalPolicyAction, TypedProperty,
};
use crate::writer::content_edit::problem::EditResult;
use crate::writer::content_edit::tree::access_control::PolicyNode;
use crate::writer::content_edit::tree::{CHILD_ORDER, EditTree, names_property};

use super::entries::{PrincipalPolicyEntry, add_principal_entry, order_before, remove_entry};
use super::policies::{
    path_property, resolve_privileges, resolve_restrictions, restrictions_child,
    session_privileges, string_property,
};
use super::privileges::Privileges;
use super::restrictions::{self, PolicyLevel};
use super::{
    EFFECTIVE_PATH, PRINCIPAL_BASED_MIXIN, PRINCIPAL_ENTRY_TYPE, PRINCIPAL_NAME, PRINCIPAL_POLICY,
    PRINCIPAL_POLICY_TYPE, PRIVILEGES, RESTRICTIONS, api_refusal, refusal,
};

/// `FilterProviderImpl`'s configured `path`.
const FILTER_ROOT: &str = "/home/users/system/sling";

/// The type of a system user's node.
const SYSTEM_USER_TYPE: &str = "rep:SystemUser";

/// How many nodes the search for a system user visits at most before it
/// refuses rather than walk an unbounded tree.
const MAXIMUM_VISITED: usize = 1_000_000;

/// One access-control operation on `principal`'s principal-based policy.
pub(crate) fn edit_principal_policy(
    tree: &mut EditTree<'_>,
    principal: &str,
    action: &PrincipalPolicyAction,
) -> EditResult<()> {
    // The client resolves the principal (`PrincipalManager.getPrincipal`):
    // a query, which flushes pending changes.
    tree.query()?;
    let user = system_user(tree, principal)?;
    let privileges = session_privileges(tree)?;
    let policy_path = user.stored_child(PRINCIPAL_POLICY);
    let exists = if tree.exists(&policy_path)? {
        if !tree.is_node_of_type(&user, PRINCIPAL_BASED_MIXIN)? {
            return Err(refusal(
                "R-ac-not-controllable",
                user.as_str(),
                format!(
                    "a {PRINCIPAL_POLICY} child without {PRINCIPAL_BASED_MIXIN}: no policy to edit"
                ),
            ));
        }
        true
    } else {
        false
    };
    let mut entries = if exists {
        read_entries(tree, &policy_path, &privileges)?
    } else {
        Vec::new()
    };
    let at = user.as_str();
    match action {
        PrincipalPolicyAction::AddEntry(entry) => {
            add_principal_entry(&mut entries, resolve(&privileges, entry, at)?);
        }
        PrincipalPolicyAction::RemoveEntry(entry) => {
            remove_entry(&mut entries, &resolve(&privileges, entry, at)?)
                .map_err(|details| api_refusal(at, details))?;
        }
        PrincipalPolicyAction::OrderEntry { entry, before } => {
            let entry = resolve(&privileges, entry, at)?;
            let before = match before {
                Some(before) => Some(resolve(&privileges, before, at)?),
                None => None,
            };
            order_before(&mut entries, &entry, before.as_ref())
                .map_err(|details| api_refusal(at, details))?;
        }
        PrincipalPolicyAction::SetEntries(given) => {
            entries.clear();
            for entry in given {
                add_principal_entry(&mut entries, resolve(&privileges, entry, at)?);
            }
        }
        PrincipalPolicyAction::RemovePolicy => {
            if !exists {
                return Err(api_refusal(
                    at,
                    format!("AccessControlException: No policy to remove at {at}"),
                ));
            }
            return tree.remove_policy_node(&policy_path);
        }
    }
    set_policy(tree, &user, principal, &privileges, &entries)
}

/// Q(principal) (§4.2): the node of type `rep:SystemUser` at or below
/// the filter root whose `rep:principalName` is `principal`, as the
/// session sees it; **R-ac-principal** when there is none.
fn system_user(tree: &EditTree<'_>, principal: &str) -> EditResult<ContentPath> {
    let root = ContentPath::parse(FILTER_ROOT)
        .unwrap_or_else(|_| unreachable!("the filter root is a valid path"));
    let missing = || {
        refusal(
            "R-ac-principal",
            "/",
            format!(
                "{principal} is not a system user at or below {FILTER_ROOT}: Oak offers no \
                 principal-based policy for it"
            ),
        )
    };
    if !tree.exists(&root)? {
        return Err(missing());
    }
    let mut pending = vec![root];
    let mut visited = 0_usize;
    while let Some(path) = pending.pop() {
        visited += 1;
        if visited > MAXIMUM_VISITED {
            return Err(refusal(
                "R-ac-principal",
                FILTER_ROOT,
                "the system-user tree is larger than froe searches",
            ));
        }
        if let Some(item) = tree.item(&path)?
            && item.is_primary(SYSTEM_USER_TYPE)
            && item.text(PRINCIPAL_NAME).as_deref() == Some(principal)
        {
            return Ok(path);
        }
        for name in tree.visible_child_names(&path)?.into_iter().rev() {
            pending.push(path.stored_child(&name));
        }
    }
    Err(missing())
}

/// `createPolicy`'s entries (§4.3): each `rep:PrincipalEntry` child in
/// `getChildren()` order whose restrictions validate.
fn read_entries(
    tree: &EditTree<'_>,
    policy_path: &ContentPath,
    privileges: &Privileges,
) -> EditResult<Vec<PrincipalPolicyEntry>> {
    let mut entries = Vec::new();
    for name in tree.visible_child_names(policy_path)? {
        let path = policy_path.stored_child(&name);
        let Some(entry) = tree.item(&path)? else {
            continue;
        };
        if !entry.is_primary(PRINCIPAL_ENTRY_TYPE) {
            continue;
        }
        let Some(effective) = entry.text(EFFECTIVE_PATH) else {
            return Err(api_refusal(
                path.as_str(),
                "the entry has no rep:effectivePath: Oak cannot read the policy",
            ));
        };
        let effective_path = (!effective.is_empty()).then_some(effective);
        let level = level_of(effective_path.as_deref());
        // `Utils.hasValidRestrictions` and `Utils.readRestrictions`
        // (`oak-authorization-principalbased`): only a `rep:restrictions`
        // child holds restrictions. Without one the entry is valid and has
        // none — unlike the default ACL's backward-compatible reading of
        // the entry's own properties, which would take `rep:effectivePath`
        // for an unsupported restriction.
        let restriction_properties = match tree.item(&path.stored_child(RESTRICTIONS))? {
            Some(child) => child.properties,
            None => Vec::new(),
        };
        if restrictions::validate(level, &restriction_properties).is_err() {
            continue;
        }
        let names = entry.texts(PRIVILEGES);
        entries.push(PrincipalPolicyEntry {
            effective_path,
            bits: privileges.bits(names.iter().map(String::as_str)),
            restrictions: restrictions::read(level, &restriction_properties),
        });
    }
    Ok(entries)
}

/// The level an effective path addresses.
pub(crate) fn level_of(effective_path: Option<&str>) -> PolicyLevel {
    match effective_path {
        Some(_) => PolicyLevel::Node,
        None => PolicyLevel::Repository,
    }
}

/// The entry an operation describes, as `addEntry` builds it.
fn resolve(
    privileges: &Privileges,
    entry: &PrincipalEntry,
    at: &str,
) -> EditResult<PrincipalPolicyEntry> {
    let effective_path = entry
        .effective_path
        .as_ref()
        .map(|path| path.as_str().to_owned());
    let level = level_of(effective_path.as_deref());
    Ok(PrincipalPolicyEntry {
        bits: resolve_privileges(privileges, &entry.privileges, at)?,
        restrictions: resolve_restrictions(level, &entry.restrictions, at)?,
        effective_path,
    })
}

/// `setPolicy` (§4.3): the old policy removed, the mixin added through
/// `TreeUtil.addMixin`, and the policy written anew.
fn set_policy(
    tree: &mut EditTree<'_>,
    user: &ContentPath,
    principal: &str,
    privileges: &Privileges,
    entries: &[PrincipalPolicyEntry],
) -> EditResult<()> {
    tree.add_mixin_checked(user, PRINCIPAL_BASED_MIXIN)?;
    let names: Vec<String> = (0..entries.len())
        .map(|index| format!("entry{index}"))
        .collect();
    let children = entries
        .iter()
        .zip(&names)
        .map(|(entry, name)| (name.clone(), entry_node(entry, privileges)))
        .collect();
    let policy = PolicyNode {
        primary_type: PRINCIPAL_POLICY_TYPE.to_owned(),
        properties: vec![
            (CHILD_ORDER.to_owned(), names_property(names)),
            (PRINCIPAL_NAME.to_owned(), string_property(principal)),
        ],
        children,
    };
    tree.write_fresh_child(user, PRINCIPAL_POLICY, &policy)
}

fn entry_node(entry: &PrincipalPolicyEntry, privileges: &Privileges) -> PolicyNode {
    let properties: Vec<(String, TypedProperty)> = vec![
        (
            EFFECTIVE_PATH.to_owned(),
            path_property(entry.effective_path.as_deref().unwrap_or("")),
        ),
        (
            PRIVILEGES.to_owned(),
            names_property(privileges.names(&entry.bits)),
        ),
    ];
    PolicyNode {
        primary_type: PRINCIPAL_ENTRY_TYPE.to_owned(),
        properties,
        children: restrictions_child(&entry.restrictions),
    }
}
