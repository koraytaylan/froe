//! User management (`write-user-management.md`): the twelve operations of
//! §9 as the `UserManager`, `User`, `Group`, `Impersonation` and
//! `Authorizable` calls an administrative session makes under the pinned
//! Sling configuration (§1), and the validators the commit runs on user
//! content (§5).
//!
//! * [`creation`] is `createUser`, `createSystemUser` and `createGroup`
//!   (§2): the random node name, the folder structure, the autocreated
//!   items, the content ID as `jcr:uuid` ([`content_identifier`], §2.4),
//!   the password hash ([`password`], §2.6), and `AccessControlAction`'s
//!   entry (§2.7), written through the access-control code so the commit's
//!   `PermissionHook` follows it.
//! * [`membership`] is `addMembers` and `removeMembers` by ID with the
//!   besteffort import behaviour (§3): `rep:members` weak references, the
//!   overflow nodes of `rep:membersList`, Java hash order.
//! * [`calls`] is password change, disable, impersonation, the
//!   authorizable's properties by relative path, and removal (§2.6, §4).
//! * [`validators`] is `UserValidator` (codes 20–33), `CacheValidator`
//!   (34), `TokenValidator` (60–69) and `ExternalIdentityValidator`
//!   (70–75) for an administrative, non-system session (§5).
//!
//! An authorizable is resolved by ID as §6.3 specifies: an authorizable
//! created earlier in the same tree is the object the creation returned;
//! otherwise the committed `uuid` index (or, without one, the authorizable
//! roots) names a path, which must still hold an authorizable in the
//! session. Oak's lookups do not see transient creations, so a second
//! creation of an ID or principal in one tree is refused as the unique
//! index would fail the commit.
//!
//! Refusals: **R-um-api** (the call throws, with Oak's exception),
//! **R-um-duplicate** (`OakConstraint0030` of the unique indexes, decided
//! before the commit) and **R-user-validator** (a validator's code). An
//! absolute intermediate path cut inside a character leaves a name only
//! Java holds, settled at the save as Oak's commit settles it
//! (`tree::java_names`, §2.3). The orders Java hash collections and the
//! session's child order decide — tree bins included — are reproduced
//! (§3.2).

mod calls;
mod content_identifier;
mod creation;
mod membership;
mod password;
pub(crate) mod validators;

#[cfg(test)]
mod tests;

use crate::content::node::NodeState;
use crate::writer::content_edit::access_control::{Item, value_text};
use crate::writer::content_edit::model::{ContentPath, TypedProperty, TypedValue, UserAction};
use crate::writer::content_edit::problem::{EditError, EditResult};
use crate::writer::content_edit::snapshot::typed_property;
use crate::writer::content_edit::tree::EditTree;

pub(crate) use content_identifier::content_identifier;

/// `usersPath` (§1.1).
pub(crate) const USERS_PATH: &str = "/home/users";
/// `groupsPath` (§1.1).
pub(crate) const GROUPS_PATH: &str = "/home/groups";
/// `systemRelativePath` (§1.1).
const SYSTEM_RELATIVE_PATH: &str = "system";
/// `UserUtil.getAdminId`'s default.
pub(crate) const ADMIN_ID: &str = "admin";
/// `UserUtil.getAnonymousId`'s default.
const ANONYMOUS_ID: &str = "anonymous";
/// `EveryonePrincipal.NAME`.
const EVERYONE: &str = "everyone";

/// `NT_REP_USER`.
pub(crate) const USER_TYPE: &str = "rep:User";
/// `NT_REP_SYSTEM_USER`.
pub(crate) const SYSTEM_USER_TYPE: &str = "rep:SystemUser";
/// `NT_REP_GROUP`.
pub(crate) const GROUP_TYPE: &str = "rep:Group";
/// `NT_REP_AUTHORIZABLE_FOLDER`.
pub(crate) const FOLDER_TYPE: &str = "rep:AuthorizableFolder";

/// `REP_AUTHORIZABLE_ID`.
pub(crate) const AUTHORIZABLE_ID: &str = "rep:authorizableId";
/// `REP_PRINCIPAL_NAME`.
pub(crate) const PRINCIPAL_NAME: &str = "rep:principalName";
/// `REP_PASSWORD`.
pub(crate) const PASSWORD: &str = "rep:password";
/// `REP_DISABLED`.
const DISABLED: &str = "rep:disabled";
/// `REP_IMPERSONATORS`.
const IMPERSONATORS: &str = "rep:impersonators";
/// `REP_MEMBERS`.
const MEMBERS: &str = "rep:members";
/// `REP_MEMBERS_LIST`.
const MEMBERS_LIST: &str = "rep:membersList";
/// `JCR_UUID`.
pub(crate) const UUID: &str = "jcr:uuid";

/// What `UserUtil.getType` reads from a node's exact primary type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AuthorizableKind {
    User,
    SystemUser,
    Group,
}

impl AuthorizableKind {
    /// The kind of a node of `primary_type`; `None` for any other type.
    pub(crate) fn of_primary(primary_type: Option<&str>) -> Option<Self> {
        match primary_type? {
            USER_TYPE => Some(Self::User),
            SYSTEM_USER_TYPE => Some(Self::SystemUser),
            GROUP_TYPE => Some(Self::Group),
            _ => None,
        }
    }

    /// The primary type a creation writes.
    fn primary_type(self) -> &'static str {
        match self {
            Self::User => USER_TYPE,
            Self::SystemUser => SYSTEM_USER_TYPE,
            Self::Group => GROUP_TYPE,
        }
    }

    /// The name reports use.
    fn name(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::SystemUser => "system-user",
            Self::Group => "group",
        }
    }

    fn is_user(self) -> bool {
        self != Self::Group
    }
}

/// What a user-management call reported without failing the batch
/// (`write-user-management.md` §9, "Outcomes Oak reports without
/// throwing").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UserEventKind {
    /// An authorizable was created.
    Created,
    /// An authorizable was removed.
    Removed,
    /// `addMembers` returned these IDs as failed: the group itself,
    /// already a member, or the `everyone` group.
    MembersNotAdded,
    /// `removeMembers` returned these IDs as failed: not a member.
    MembersNotRemoved,
    /// `grantImpersonation` returned `false`.
    ImpersonationNotGranted,
    /// `revokeImpersonation` returned `false`.
    ImpersonationNotRevoked,
    /// `removeProperty` returned `false`: no such property.
    PropertyAbsent,
    /// `disable(null)` on a user that is not disabled: nothing written.
    NotDisabled,
}

impl UserEventKind {
    /// The kind's name in reports.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            UserEventKind::Created => "created",
            UserEventKind::Removed => "removed",
            UserEventKind::MembersNotAdded => "members-not-added",
            UserEventKind::MembersNotRemoved => "members-not-removed",
            UserEventKind::ImpersonationNotGranted => "impersonation-not-granted",
            UserEventKind::ImpersonationNotRevoked => "impersonation-not-revoked",
            UserEventKind::PropertyAbsent => "property-absent",
            UserEventKind::NotDisabled => "not-disabled",
        }
    }
}

/// One thing a user-management call reported.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserEvent {
    /// What happened.
    pub kind: UserEventKind,
    /// The authorizable's ID, as the operation named it.
    pub id: String,
    /// The authorizable's path.
    pub path: String,
    /// The created kind, the failed IDs, the principal or the property.
    pub detail: Option<String>,
}

/// An authorizable created in the current tree: the object `createUser`
/// returned, which later operations of the same session call methods on.
#[derive(Clone, Debug)]
struct Created {
    content_identifier: String,
    principal: String,
    path: ContentPath,
    /// The session's root flushes when it was created.
    flushes: u32,
}

impl Created {
    /// `AuthorizableImpl.getTree()`: the object's tree no longer exists
    /// once a root flush rebased the session past a folder only its Java
    /// name found (`EditTree::replay_flushes`): `MutableTree` looks the
    /// Java string up again, which no written entry answers.
    fn connected(&self, tree: &EditTree<'_>, id: &str) -> EditResult<()> {
        if tree.flushes() > self.flushes && self.path.segments().any(crate::java_name::is_java_only)
        {
            return Err(api_refusal(
                id,
                format!(
                    "IllegalStateException: Authorizable {id}: underlying tree has been \
                     disconnected."
                ),
            ));
        }
        Ok(())
    }
}

/// The user manager's state over one tree.
#[derive(Clone, Debug, Default)]
pub(crate) struct UserState {
    created: Vec<Created>,
    events: Vec<UserEvent>,
}

impl UserState {
    pub(crate) fn take_events(&mut self) -> Vec<UserEvent> {
        std::mem::take(&mut self.events)
    }

    fn report(
        &mut self,
        kind: UserEventKind,
        id: &str,
        path: &ContentPath,
        detail: Option<String>,
    ) {
        self.events.push(UserEvent {
            kind,
            id: id.to_owned(),
            path: crate::java_name::scrub(path.as_str()).into_owned(),
            detail,
        });
    }
}

/// An authorizable as a call sees it.
#[derive(Clone, Debug)]
pub(crate) struct Authorizable {
    /// `UserUtil.getAuthorizableId`: `rep:authorizableId`, or the node name
    /// unescaped.
    id: String,
    path: ContentPath,
    kind: AuthorizableKind,
    item: Item,
}

impl Authorizable {
    fn principal(&self) -> Option<String> {
        self.item.text(PRINCIPAL_NAME)
    }

    /// `User.isAdmin()`.
    fn is_admin(&self) -> bool {
        self.kind.is_user() && self.id == ADMIN_ID
    }
}

/// A single `STRING` property.
fn string(text: &str) -> TypedProperty {
    TypedProperty::single(TypedValue::String(text.to_owned()))
}

/// **R-um-api**: the call throws.
fn api_refusal(at: &str, details: impl Into<String>) -> EditError {
    EditError::rule("R-um-api", at, details)
}

/// One user-management operation on the tree (`write-user-management.md`
/// §9).
pub(crate) fn apply(tree: &mut EditTree<'_>, id: &str, action: &UserAction) -> EditResult<()> {
    match action {
        UserAction::CreateUser {
            password,
            principal,
            intermediate_path,
            pins,
        } => creation::create(
            tree,
            &creation::Request {
                id,
                kind: AuthorizableKind::User,
                principal: principal.as_deref().unwrap_or(id),
                intermediate_path: intermediate_path.as_deref(),
                password: password.as_ref(),
                pins,
            },
        ),
        UserAction::CreateSystemUser {
            intermediate_path,
            pins,
        } => creation::create(
            tree,
            &creation::Request {
                id,
                kind: AuthorizableKind::SystemUser,
                principal: id,
                intermediate_path: intermediate_path.as_deref(),
                password: None,
                pins,
            },
        ),
        UserAction::CreateGroup {
            principal,
            intermediate_path,
            pins,
        } => creation::create(
            tree,
            &creation::Request {
                id,
                kind: AuthorizableKind::Group,
                principal: principal.as_deref().unwrap_or(id),
                intermediate_path: intermediate_path.as_deref(),
                password: None,
                pins,
            },
        ),
        UserAction::AddMembers(members) => {
            let group = resolve_group(tree, id)?;
            membership::add_members(tree, id, &group, members)
        }
        UserAction::RemoveMembers(members) => {
            let group = resolve_group(tree, id)?;
            membership::remove_members(tree, id, &group, members)
        }
        other => calls::apply(tree, id, other),
    }
}

/// `getAuthorizable(id)` for an operation: an authorizable, or the call
/// has no object to be made on.
fn resolve(tree: &mut EditTree<'_>, id: &str) -> EditResult<Authorizable> {
    find(tree, id)?.ok_or_else(|| {
        api_refusal(
            id,
            format!("getAuthorizable(\"{id}\") returns null: there is no such user or group"),
        )
    })
}

/// `getAuthorizable(id, Group.class)`.
fn resolve_group(tree: &mut EditTree<'_>, id: &str) -> EditResult<Authorizable> {
    let authorizable = resolve(tree, id)?;
    if authorizable.kind != AuthorizableKind::Group {
        return Err(api_refusal(
            authorizable.path.as_str(),
            format!("AuthorizableTypeException: Authorizable '{id}' is not a Group"),
        ));
    }
    Ok(authorizable)
}

/// `getAuthorizable(id, User.class)`.
fn resolve_user(tree: &mut EditTree<'_>, id: &str) -> EditResult<Authorizable> {
    let authorizable = resolve(tree, id)?;
    if !authorizable.kind.is_user() {
        return Err(api_refusal(
            authorizable.path.as_str(),
            format!("AuthorizableTypeException: Authorizable '{id}' is not a User"),
        ));
    }
    Ok(authorizable)
}

/// The authorizable `id` resolves to (§6.3): one created in this tree, or
/// the committed one, if the session still holds it.
fn find(tree: &mut EditTree<'_>, id: &str) -> EditResult<Option<Authorizable>> {
    let content_identifier = content_identifier(id);
    if let Some(created) = tree
        .user_state_view()
        .created
        .iter()
        .rev()
        .find(|created| created.content_identifier == content_identifier)
    {
        created.connected(tree, id)?;
        return authorizable_at(tree, &created.path);
    }
    // `getAuthorizable(id)`: a query, which flushes pending changes.
    tree.query()?;
    find_committed(tree, &content_identifier)
}

/// `AuthorizableImpl.getTree()` on the object an operation holds, after
/// a lookup it made flushed the root: the object `createUser` returned
/// may be disconnected since.
fn held(tree: &EditTree<'_>, id: &str) -> EditResult<()> {
    let content_identifier = content_identifier(id);
    match tree
        .user_state_view()
        .created
        .iter()
        .rev()
        .find(|created| created.content_identifier == content_identifier)
    {
        Some(created) => created.connected(tree, id),
        None => Ok(()),
    }
}

/// `UserProvider.getAuthorizable(id)` over the committed state: the `uuid`
/// index's path for the content ID, read in the session.
fn find_committed(
    tree: &EditTree<'_>,
    content_identifier: &str,
) -> EditResult<Option<Authorizable>> {
    for path in committed_paths(tree, "uuid", UUID, content_identifier)? {
        if let Some(authorizable) = authorizable_at(tree, &path)? {
            return Ok(Some(authorizable));
        }
    }
    Ok(None)
}

/// `getAuthorizable(principal)`: one created in this tree with that
/// principal name, else the committed `principalName` index's path, read in
/// the session — whose `rep:principalName` must still be the name, as the
/// query's condition is evaluated on the session's tree.
fn find_by_principal(tree: &EditTree<'_>, principal: &str) -> EditResult<Option<Authorizable>> {
    if let Some(created) = tree
        .user_state_view()
        .created
        .iter()
        .rev()
        .find(|created| created.principal == principal)
        && let Some(authorizable) = authorizable_at(tree, &created.path)?
    {
        return Ok(Some(authorizable));
    }
    find_committed_principal(tree, principal)
}

/// The committed half of [`find_by_principal`].
fn find_committed_principal(
    tree: &EditTree<'_>,
    principal: &str,
) -> EditResult<Option<Authorizable>> {
    for path in committed_paths(tree, "principalName", PRINCIPAL_NAME, principal)? {
        if let Some(authorizable) = authorizable_at(tree, &path)?
            && authorizable.principal().as_deref() == Some(principal)
        {
            return Ok(Some(authorizable));
        }
    }
    Ok(None)
}

/// The authorizable at `path` in the session; `None` when no node of an
/// authorizable type is there.
fn authorizable_at(tree: &EditTree<'_>, path: &ContentPath) -> EditResult<Option<Authorizable>> {
    let Some(item) = tree.item(path)? else {
        return Ok(None);
    };
    let Some(kind) = AuthorizableKind::of_primary(item.primary_type.as_deref()) else {
        return Ok(None);
    };
    let id = item
        .text(AUTHORIZABLE_ID)
        .unwrap_or_else(|| unescape_illegal_jcr_characters(path.name().unwrap_or_default()));
    Ok(Some(Authorizable {
        id,
        path: path.clone(),
        kind,
        item,
    }))
}

/// The committed paths whose `property` is `value`: through the unique
/// index `/oak:index/<definition>` when the store has it, else by a walk of
/// the authorizable roots.
fn committed_paths(
    tree: &EditTree<'_>,
    definition: &str,
    property: &str,
    value: &str,
) -> EditResult<Vec<ContentPath>> {
    let definition_path = ContentPath::root()
        .stored_child("oak:index")
        .stored_child(definition);
    if let Some(definition) = tree.stored_view(&definition_path)?
        && crate::index::strict_boolean(definition.property("unique")?.as_ref())
    {
        let key = crate::index::property::key_encoding::encode_key(value);
        let Some(entry) = definition
            .child_node(":index")?
            .map(|storage| storage.child_node(&key))
            .transpose()?
            .flatten()
        else {
            return Ok(Vec::new());
        };
        let paths = match entry.property("entry")? {
            Some(paths) => typed_property(paths)
                .values()
                .iter()
                .filter_map(value_text)
                .filter_map(|text| ContentPath::parse(&text).ok())
                .collect(),
            None => Vec::new(),
        };
        return Ok(paths);
    }
    let mut found = Vec::new();
    for root in [USERS_PATH, GROUPS_PATH] {
        let root = ContentPath::parse(root).unwrap_or_else(|_| ContentPath::root());
        if let Some(state) = tree.stored_view(&root)? {
            walk_matching(state, root, property, value, &mut found)?;
        }
    }
    Ok(found)
}

/// Every node at or below `start` whose `property` is the single text
/// `value`, visible children only, with an explicit stack.
fn walk_matching(
    start: NodeState<'_>,
    start_path: ContentPath,
    property: &str,
    value: &str,
    found: &mut Vec<ContentPath>,
) -> EditResult<()> {
    let mut pending = vec![(start, start_path)];
    while let Some((state, path)) = pending.pop() {
        if let Some(stored) = state.property(property)? {
            let typed = typed_property(stored);
            if !typed.is_multiple()
                && typed.values().first().and_then(value_text).as_deref() == Some(value)
            {
                found.push(path.clone());
            }
        }
        for (name, child) in state.child_node_entries()? {
            if !name.starts_with(':') {
                pending.push((child, path.stored_child(&name)));
            }
        }
    }
    Ok(())
}

/// `Text.unescapeIllegalJcrChars` (`jackrabbit-jcr-commons` 2.22.3): each
/// `%` followed by two hexadecimal digits becomes the UTF-16 unit they
/// encode.
pub(crate) fn unescape_illegal_jcr_characters(name: &str) -> String {
    let units: Vec<u16> = name.encode_utf16().collect();
    let mut unescaped = Vec::with_capacity(units.len());
    let mut position = 0;
    let digit =
        |unit: u16| char::from_u32(u32::from(unit)).and_then(|character| character.to_digit(16));
    while position < units.len() {
        if units[position] == u16::from(b'%')
            && position + 2 < units.len()
            && let (Some(high), Some(low)) =
                (digit(units[position + 1]), digit(units[position + 2]))
        {
            unescaped.push(u16::try_from(high * 16 + low).unwrap_or(0));
            position += 3;
        } else {
            unescaped.push(units[position]);
            position += 1;
        }
    }
    String::from_utf16_lossy(&unescaped)
}
