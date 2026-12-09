//! The user-management operations (`write-user-management.md` §9): the
//! `UserManager`, `User`, `Group`, `Impersonation` and `Authorizable` calls,
//! each on the authorizable an ID names — an authorizable's path is random,
//! so it is never addressed by path.

use std::fmt;

use super::TypedProperty;

/// A password as an operation carries it.
#[derive(Clone, PartialEq, Eq)]
pub enum Password {
    /// Plaintext, hashed when the batch is planned with a fresh salt
    /// (`PasswordUtil.buildPasswordHash`, §2.6).
    Plain(String),
    /// A hash in the configured shape, `{SHA-256}<16 hex>-1000-<64 hex>`,
    /// stored verbatim.
    Hash(String),
}

impl fmt::Debug for Password {
    /// Never shows the secret.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Password::Plain(_) => formatter.write_str("Plain(<password>)"),
            Password::Hash(_) => formatter.write_str("Hash(<hash>)"),
        }
    }
}

/// Whether `hash` has the shape `PasswordUtil.buildPasswordHash` writes
/// under the image's configuration: `{SHA-256}`, a 16-digit lower-case hex
/// salt, `-1000-`, a 64-digit lower-case hex digest (§9).
#[must_use]
pub fn is_configured_password_hash(hash: &str) -> bool {
    let Some(rest) = hash.strip_prefix("{SHA-256}") else {
        return false;
    };
    let is_hex = |text: &str, length: usize| {
        text.len() == length
            && text
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    };
    match rest.split('-').collect::<Vec<_>>().as_slice() {
        [salt, "1000", digest] => is_hex(salt, 16) && is_hex(digest, 64),
        _ => false,
    }
}

/// Whether `name` is one `RandomAuthorizableNodeName` can draw (§1.2):
/// 21 characters of `[A-Za-z0-9_-]`.
#[must_use]
pub fn is_random_node_name(name: &str) -> bool {
    name.len() == 21
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

/// The values a new authorizable's creation draws at random or from the
/// session, fixed by the batch so a run can be replayed exactly (§8.3).
/// Each is a value Oak can produce.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct CreationPins {
    /// The node name: 21 characters of `[A-Za-z0-9_-]`.
    pub node_name: Option<String>,
    /// `jcr:created`, a JCR date.
    pub created: Option<String>,
    /// `jcr:createdBy`; the session user by default.
    pub created_by: Option<String>,
}

/// What an operation does to the authorizable its ID names.
#[derive(Clone, PartialEq, Debug)]
pub enum UserAction {
    /// `create-user`: `UserManager.createUser(id, password, principal,
    /// intermediatePath)`.
    CreateUser {
        /// The password; `None` creates a user without one.
        password: Option<Password>,
        /// The principal name; the ID by default.
        principal: Option<String>,
        /// Where below the user root the user goes.
        intermediate_path: Option<String>,
        /// The values fixed by the batch.
        pins: CreationPins,
    },
    /// `create-system-user`: `UserManager.createSystemUser(id,
    /// intermediatePath)`.
    CreateSystemUser {
        /// Where below the user root the user goes.
        intermediate_path: Option<String>,
        /// The values fixed by the batch.
        pins: CreationPins,
    },
    /// `create-group`: `UserManager.createGroup(id, principal,
    /// intermediatePath)`.
    CreateGroup {
        /// The principal name; the ID by default.
        principal: Option<String>,
        /// Where below the group root the group goes.
        intermediate_path: Option<String>,
        /// The values fixed by the batch.
        pins: CreationPins,
    },
    /// `add-members`: `Group.addMembers(ids…)`.
    AddMembers(Vec<String>),
    /// `remove-members`: `Group.removeMembers(ids…)`.
    RemoveMembers(Vec<String>),
    /// `set-password`: `User.changePassword(password)`.
    SetPassword(Password),
    /// `disable-user`: `User.disable(reason)`; `None` enables.
    Disable(Option<String>),
    /// `grant-impersonation`: `Impersonation.grantImpersonation`.
    GrantImpersonation(String),
    /// `revoke-impersonation`: `Impersonation.revokeImpersonation`.
    RevokeImpersonation(String),
    /// `set-authorizable-property`: `Authorizable.setProperty(relPath,
    /// value)`.
    SetProperty {
        /// The property's path relative to the authorizable.
        relative_path: String,
        /// The value, single or multiple.
        property: TypedProperty,
    },
    /// `remove-authorizable-property`: `Authorizable.removeProperty`.
    RemoveProperty {
        /// The property's path relative to the authorizable.
        relative_path: String,
    },
    /// `remove-authorizable`: `Authorizable.remove()`.
    Remove,
}

impl UserAction {
    /// The operation's `op` name in the edit format.
    #[must_use]
    pub fn operation_name(&self) -> &'static str {
        match self {
            UserAction::CreateUser { .. } => "create-user",
            UserAction::CreateSystemUser { .. } => "create-system-user",
            UserAction::CreateGroup { .. } => "create-group",
            UserAction::AddMembers(_) => "add-members",
            UserAction::RemoveMembers(_) => "remove-members",
            UserAction::SetPassword(_) => "set-password",
            UserAction::Disable(_) => "disable-user",
            UserAction::GrantImpersonation(_) => "grant-impersonation",
            UserAction::RevokeImpersonation(_) => "revoke-impersonation",
            UserAction::SetProperty { .. } => "set-authorizable-property",
            UserAction::RemoveProperty { .. } => "remove-authorizable-property",
            UserAction::Remove => "remove-authorizable",
        }
    }

    /// The field that names the authorizable: `group` for the membership
    /// operations, `id` for the others.
    #[must_use]
    pub fn identifier_field(&self) -> &'static str {
        match self {
            UserAction::AddMembers(_) | UserAction::RemoveMembers(_) => "group",
            _ => "id",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Password, is_configured_password_hash};

    #[test]
    fn only_the_configured_hash_shape_is_accepted() {
        let digest = "8d69f62925e0422a0d54308d09ce6916a94717b186e0540390affe94c9a3455c";
        assert!(is_configured_password_hash(&format!(
            "{{SHA-256}}f9b9efb34cf72c90-1000-{digest}"
        )));
        for refused in [
            format!("{{SHA-256}}f9b9efb34cf72c90-999-{digest}"),
            format!("{{SHA-1}}f9b9efb34cf72c90-1000-{digest}"),
            format!("{{SHA-256}}F9B9EFB34CF72C90-1000-{digest}"),
            format!("{{SHA-256}}f9b9efb34cf72c9-1000-{digest}"),
            format!("{{SHA-256}}f9b9efb34cf72c90-1000-{digest}0"),
            "slingshot1".to_owned(),
        ] {
            assert!(!is_configured_password_hash(&refused), "{refused}");
        }
    }

    #[test]
    fn a_password_never_shows_in_debug_output() {
        assert_eq!(
            format!("{:?}", Password::Plain("secret".to_owned())),
            "Plain(<password>)"
        );
    }
}
