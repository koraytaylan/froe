//! Access control (`write-access-control.md`): the policy content an
//! `AccessControlManager` call sequence leaves in the session, the checks
//! the commit runs on it, and the permission store `PermissionHook`
//! derives from it in the same commit.
//!
//! * [`policies`] and [`principal`] are the access-control operations of
//!   §5.2 — `add-ace`, `remove-ace`, `order-ace`, `set-acl`, `remove-acl`
//!   and the principal-based family — each the JCR sequence it names:
//!   the policy read (§2.3, §4.3), changed by the list's own rules
//!   ([`entries`], §2.4), and written back whole by `setPolicy` (§2.5),
//!   which rewrites and normalizes every entry.
//! * [`validator`] is `AccessControlValidator` (§2.7, codes 1–13) and the
//!   principal-based `PolicyValidator` (§4.4, codes 30–39), run over every
//!   commit's diff.
//! * [`permission_store`] is `PermissionHook` (§3): run after the indexes
//!   over the same diff, so its writes are never indexed (§3.7), for every
//!   edit shape — a policy edited, a subtree holding policies moved,
//!   copied or removed, a mixin removal that drops a policy.
//!
//! The session's protection of policy items for the generic operations
//! (§5.1) is the session layer's own rule: every ACL, ACE, restrictions
//! node and principal policy is protected by its parent's definition.
//!
//! [`EditTree::add_access_control_entry`] is the internal entry point for
//! code that adds an entry the way a JCR caller does — user management's
//! `AccessControlAction` (`write-user-management.md`): the entry is added
//! and the policy written in the session, and the commit's validators and
//! hook act on it like on any other policy change.

pub(crate) mod diff;
pub(crate) mod entries;
pub(crate) mod permission_store;
pub(crate) mod policies;
pub(crate) mod principal;
pub(crate) mod privileges;
pub(crate) mod restrictions;
pub(crate) mod validator;

#[cfg(test)]
mod tests;

use crate::content::node::NodeState;
use crate::error::Result;
use crate::writer::content_edit::model::{
    AccessControlEntry, ContentPath, TypedProperty, TypedValue,
};
use crate::writer::content_edit::node_types::NodeTypeRegistry;
use crate::writer::content_edit::problem::{EditError, EditResult};
use crate::writer::content_edit::snapshot::typed_property;
use crate::writer::content_edit::tree::EditTree;

/// `REP_POLICY`: a node-level ACL's name.
pub(crate) const POLICY: &str = "rep:policy";
/// `REP_REPO_POLICY`: the repository-level ACL's name, on the root.
pub(crate) const REPOSITORY_POLICY: &str = "rep:repoPolicy";
/// The principal-based policy's name, on a system user's node.
pub(crate) const PRINCIPAL_POLICY: &str = "rep:principalPolicy";
/// An entry's restrictions child.
pub(crate) const RESTRICTIONS: &str = "rep:restrictions";

/// The mixin of a node holding `rep:policy`.
pub(crate) const ACCESS_CONTROLLABLE: &str = "rep:AccessControllable";
/// The mixin of the root holding `rep:repoPolicy`.
pub(crate) const REPOSITORY_ACCESS_CONTROLLABLE: &str = "rep:RepoAccessControllable";
/// The mixin of a system user holding `rep:principalPolicy`.
pub(crate) const PRINCIPAL_BASED_MIXIN: &str = "rep:PrincipalBasedMixin";

/// `NT_REP_ACL`.
pub(crate) const ACL_TYPE: &str = "rep:ACL";
/// `NT_REP_ACE`.
pub(crate) const ACE_TYPE: &str = "rep:ACE";
/// `NT_REP_GRANT_ACE`.
pub(crate) const GRANT_TYPE: &str = "rep:GrantACE";
/// `NT_REP_DENY_ACE`.
pub(crate) const DENY_TYPE: &str = "rep:DenyACE";
/// `NT_REP_RESTRICTIONS`.
pub(crate) const RESTRICTIONS_TYPE: &str = "rep:Restrictions";
/// The principal-based policy's type.
pub(crate) const PRINCIPAL_POLICY_TYPE: &str = "rep:PrincipalPolicy";
/// A principal-based entry's type.
pub(crate) const PRINCIPAL_ENTRY_TYPE: &str = "rep:PrincipalEntry";

/// `REP_PRINCIPAL_NAME`.
pub(crate) const PRINCIPAL_NAME: &str = "rep:principalName";
/// `REP_PRIVILEGES`.
pub(crate) const PRIVILEGES: &str = "rep:privileges";
/// A principal entry's `rep:effectivePath`.
pub(crate) const EFFECTIVE_PATH: &str = "rep:effectivePath";

/// `AC_NODETYPE_NAMES`.
pub(crate) const ACCESS_CONTROL_TYPES: [&str; 6] = [
    "rep:Policy",
    ACL_TYPE,
    ACE_TYPE,
    DENY_TYPE,
    GRANT_TYPE,
    RESTRICTIONS_TYPE,
];

/// A node's types and visible properties, read once — from the session's
/// overlay or from a stored state — for the access-control code to judge.
#[derive(Clone, Debug, Default)]
pub(crate) struct Item {
    /// The `NAME` `jcr:primaryType`.
    pub(crate) primary_type: Option<String>,
    /// The mixins.
    pub(crate) mixins: Vec<String>,
    /// Every visible property other than the two type properties.
    pub(crate) properties: Vec<(String, TypedProperty)>,
}

impl Item {
    /// The item of a stored node.
    pub(crate) fn of_state(state: &NodeState<'_>) -> Result<Self> {
        let template = state.template()?;
        Ok(Self {
            primary_type: template.primary_type.clone(),
            mixins: template.mixin_types.clone(),
            properties: state
                .stored_properties()?
                .into_iter()
                .filter(|property| !property.name.starts_with(':'))
                .map(|property| (property.name.clone(), typed_property(property)))
                .collect(),
        })
    }

    /// The property `name`.
    pub(crate) fn property(&self, name: &str) -> Option<&TypedProperty> {
        self.properties
            .iter()
            .find(|(existing, _)| existing == name)
            .map(|(_, property)| property)
    }

    /// The text of a single-valued textual property (`TreeUtil.getString`).
    pub(crate) fn text(&self, name: &str) -> Option<String> {
        let property = self.property(name)?;
        if property.is_multiple() {
            return None;
        }
        property.values().first().and_then(value_text)
    }

    /// The texts of a property's values (`TreeUtil.getNames`); empty when
    /// absent.
    pub(crate) fn texts(&self, name: &str) -> Vec<String> {
        self.property(name)
            .map(|property| property.values().iter().filter_map(value_text).collect())
            .unwrap_or_default()
    }

    /// Whether the primary type is exactly `name`.
    pub(crate) fn is_primary(&self, name: &str) -> bool {
        self.primary_type.as_deref() == Some(name)
    }

    /// `TypePredicate` / `isNodeType`: the primary type or a mixin is
    /// `name` or has it as a supertype.
    pub(crate) fn is_of_type(&self, registry: &NodeTypeRegistry<'_>, name: &str) -> Result<bool> {
        for type_name in self.primary_type.iter().chain(self.mixins.iter()) {
            if type_name == name {
                return Ok(true);
            }
            if let Some(node_type) = registry.get(type_name)?
                && node_type.is_node_type(name)
            {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

/// The text of a value Oak reads as a string.
pub(crate) fn value_text(value: &TypedValue) -> Option<String> {
    match value {
        TypedValue::String(text)
        | TypedValue::Name(text)
        | TypedValue::Path(text)
        | TypedValue::Date(text)
        | TypedValue::Uri(text)
        | TypedValue::Reference(text)
        | TypedValue::WeakReference(text)
        | TypedValue::Decimal(text) => Some(text.clone()),
        TypedValue::Long(long) => Some(long.to_string()),
        TypedValue::Boolean(flag) => Some(flag.to_string()),
        TypedValue::Double(_) | TypedValue::Binary(_) => None,
    }
}

/// `Text.escapeIllegalJcrChars` (`jackrabbit-jcr-commons` 2.22.3, §3.2):
/// each of `% / : [ ] * | \t \r \n`, a `.` in a name shorter than three
/// characters, and a space at the first or last position becomes `%` and
/// two upper-case hex digits of the UTF-16 unit.
pub(crate) fn escape_illegal_jcr_characters(name: &str) -> String {
    let units: Vec<u16> = name.encode_utf16().collect();
    let length = units.len();
    let mut escaped: Vec<u16> = Vec::with_capacity(length);
    for (position, unit) in units.iter().copied().enumerate() {
        let illegal = matches!(
            char::from_u32(u32::from(unit)),
            Some('%' | '/' | ':' | '[' | ']' | '*' | '|' | '\t' | '\r' | '\n')
        ) || (unit == u16::from(b'.') && length < 3)
            || (unit == u16::from(b' ') && (position == 0 || position + 1 == length));
        if illegal {
            const HEX: &[u8; 16] = b"0123456789ABCDEF";
            escaped.push(u16::from(b'%'));
            escaped.push(u16::from(HEX[usize::from(unit / 16) % 16]));
            escaped.push(u16::from(HEX[usize::from(unit % 16)]));
        } else {
            escaped.push(unit);
        }
    }
    String::from_utf16_lossy(&escaped)
}

/// A refusal by an access-control rule of §7.
pub(crate) fn refusal(
    rule: &'static str,
    path: impl Into<String>,
    details: impl Into<String>,
) -> EditError {
    EditError::rule(rule, path, details)
}

/// **R-ac-api**: the JCR call throws.
pub(crate) fn api_refusal(path: impl Into<String>, details: impl Into<String>) -> EditError {
    refusal("R-ac-api", path, details)
}

/// The text of a path for messages: `null` for the repository level.
pub(crate) fn path_text(path: Option<&ContentPath>) -> String {
    path.map_or_else(|| "null".to_owned(), |path| path.as_str().to_owned())
}

impl EditTree<'_> {
    /// `AccessControlAction`'s call sequence, for user management
    /// (`write-user-management.md`): the policy at `path` (`None` for the
    /// repository level) read or created, `entry` added with `addEntry`'s
    /// merge, and the policy written back with `setPolicy`. The commit's
    /// validators and `PermissionHook` act on the result like on any
    /// policy edit.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "user management (task 1208) is the production caller"
        )
    )]
    pub(crate) fn add_access_control_entry(
        &mut self,
        path: Option<&ContentPath>,
        entry: &AccessControlEntry,
    ) -> EditResult<()> {
        policies::edit_policy(
            self,
            path,
            &crate::writer::content_edit::model::PolicyAction::AddEntry(entry.clone()),
        )
    }
}
