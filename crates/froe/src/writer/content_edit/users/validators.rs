//! The commit's validators for user content (`write-user-management.md`
//! §5), for an administrative session that is no system principal, as
//! Oak 1.90.0 writes them (unchanged at `4984c4cf26`):
//!
//! * `UserValidator` (`oak-core` `security/user/UserValidator.java`) —
//!   `OakConstraint0020`–`0029`, `0032`, `0033`; an added authorizable is
//!   checked for its hierarchy (28, 29), its principal (26), then a system
//!   user's password (32, 33);
//! * `CacheValidator` (`security/user/CacheValidatorProvider.java`) —
//!   `OakConstraint0034`;
//! * `TokenValidator` (`security/authentication/token/
//!   TokenValidatorProvider.java`) — `OakConstraint0061`–`0069`: no commit
//!   is the token provider's, so `verifyCommitInfo` (63) fires before the
//!   checks behind it (60, 65–67);
//! * `ExternalIdentityValidator` (`oak-auth-external` `…/impl/principal/
//!   ExternalIdentityValidatorProvider.java`) — `OakConstraint0070`,
//!   `0073`–`0075`, with `protectExternalId` (71 and 72 sit behind 70).
//!
//! `PasswordUtil.isPlainTextPassword` (`oak-security-spi`) decides code 24
//! by the JDK's providers; the names are those the image's Temurin
//! 21.0.10+7 reports through the public JCA API (see
//! [`DIGEST_ALGORITHMS`]).
//!
//! One walk of the commit's diff ([`walk`]) runs all four: parents before
//! children; per node the parent's `childNodeAdded`/`childNodeChanged`
//! checks, then the `jcr:primaryType` change, then the other properties
//! in the after state's order, then the deleted ones. A deleted subtree is
//! entered only where `UserValidator` enters it — below a deleted node
//! that is no authorizable — as the other three return no validator for a
//! deleted child. Messages are Oak's. A failure is refused as
//! **R-user-validator** with Oak's code and message.

use crate::content::node::NodeState;
use crate::writer::content_edit::access_control::Item;
use crate::writer::content_edit::access_control::diff::{Descend, DiffNode, walk};
use crate::writer::content_edit::model::{ContentPath, TypedProperty, TypedValue};
use crate::writer::content_edit::node_types::NodeTypeRegistry;
use crate::writer::content_edit::problem::{EditError, EditResult};

use super::content_identifier::content_identifier;
use super::{
    ADMIN_ID, AUTHORIZABLE_ID, AuthorizableKind, DISABLED, FOLDER_TYPE, GROUPS_PATH, PASSWORD,
    PRINCIPAL_NAME, USER_TYPE, USERS_PATH, UUID, unescape_illegal_jcr_characters,
};

/// `UserConstants.REP_PWD`.
const PASSWORD_NODE: &str = "rep:pwd";
/// `CacheConstants.REP_CACHE`.
const CACHE_NAME: &str = "rep:cache";
/// `CacheConstants.NT_REP_CACHE`.
const CACHE_TYPE: &str = "rep:Cache";
/// `TokenConstants.TOKENS_NODE_NAME`.
const TOKENS_NAME: &str = ".tokens";
/// `TokenConstants.TOKENS_NT_NAME`.
const TOKENS_TYPE: &str = "rep:Unstructured";
/// `TokenConstants.TOKEN_NT_NAME`.
const TOKEN_TYPE: &str = "rep:Token";
/// `TokenConstants.TOKEN_ATTRIBUTE_KEY`.
const TOKEN_KEY: &str = "rep:token.key";
/// `TokenConstants.TOKEN_ATTRIBUTE_EXPIRY`.
const TOKEN_EXPIRY: &str = "rep:token.exp";
/// `ExternalIdentityConstants.REP_EXTERNAL_PRINCIPAL_NAMES`.
const EXTERNAL_PRINCIPAL_NAMES: &str = "rep:externalPrincipalNames";
/// `ExternalIdentityConstants.REP_EXTERNAL_ID`.
const EXTERNAL_ID: &str = "rep:externalId";
/// `UserConstants.DEFAULT_SYSTEM_RELATIVE_PATH` below the users root.
const SYSTEM_USERS_PATH: &str = "/home/users/system";

/// The `MessageDigest` names and aliases of the image's JDK (Temurin
/// 21.0.10+7): MD2, MD5, SHA-1, SHA-224 to SHA-512, SHA-512/224,
/// SHA-512/256 and SHA3-224 to SHA3-512, each with its `OID.<oid>` and
/// `<oid>` aliases and any other names it is known by. This is exactly what
/// the public API reports in the image: every `MessageDigest` service of
/// `Security.getProviders()` plus every `Alg.Alias.MessageDigest.*` key of
/// those providers. Upper-cased: the JCA looks names up case-insensitively.
const DIGEST_ALGORITHMS: &[&str] = &[
    "MD2",
    "OID.1.2.840.113549.2.2",
    "1.2.840.113549.2.2",
    "MD5",
    "OID.1.2.840.113549.2.5",
    "1.2.840.113549.2.5",
    "SHA-1",
    "OID.1.3.14.3.2.26",
    "1.3.14.3.2.26",
    "SHA",
    "SHA1",
    "SHA-224",
    "OID.2.16.840.1.101.3.4.2.4",
    "2.16.840.1.101.3.4.2.4",
    "SHA224",
    "SHA-256",
    "OID.2.16.840.1.101.3.4.2.1",
    "2.16.840.1.101.3.4.2.1",
    "SHA256",
    "SHA-384",
    "OID.2.16.840.1.101.3.4.2.2",
    "2.16.840.1.101.3.4.2.2",
    "SHA384",
    "SHA-512",
    "OID.2.16.840.1.101.3.4.2.3",
    "2.16.840.1.101.3.4.2.3",
    "SHA512",
    "SHA-512/224",
    "OID.2.16.840.1.101.3.4.2.5",
    "2.16.840.1.101.3.4.2.5",
    "SHA512/224",
    "SHA-512/256",
    "OID.2.16.840.1.101.3.4.2.6",
    "2.16.840.1.101.3.4.2.6",
    "SHA512/256",
    "SHA3-224",
    "OID.2.16.840.1.101.3.4.2.7",
    "2.16.840.1.101.3.4.2.7",
    "SHA3-256",
    "OID.2.16.840.1.101.3.4.2.8",
    "2.16.840.1.101.3.4.2.8",
    "SHA3-384",
    "OID.2.16.840.1.101.3.4.2.9",
    "2.16.840.1.101.3.4.2.9",
    "SHA3-512",
    "OID.2.16.840.1.101.3.4.2.10",
    "2.16.840.1.101.3.4.2.10",
];

/// The `SecretKeyFactory` names `PasswordUtil` tries for an algorithm that
/// starts with `PBKDF2` (case-sensitive): every `SecretKeyFactory` service
/// or alias of the image's providers whose name starts with `PBKDF2`, as
/// the public API reports them (the same probe as [`DIGEST_ALGORITHMS`]),
/// upper-cased. Their OID aliases never start with `PBKDF2`, so
/// `PasswordUtil` never reaches them.
const PBKDF2_ALGORITHMS: &[&str] = &[
    "PBKDF2WITHHMACSHA1",
    "PBKDF2WITHHMACSHA224",
    "PBKDF2WITHHMACSHA256",
    "PBKDF2WITHHMACSHA384",
    "PBKDF2WITHHMACSHA512",
    "PBKDF2WITHHMACSHA512/224",
    "PBKDF2WITHHMACSHA512/256",
];

/// **R-user-validator**: a validator's `OakConstraint` failure.
fn violation(code: u32, path: &ContentPath, message: impl std::fmt::Display) -> EditError {
    EditError::rule(
        "R-user-validator",
        path.as_str(),
        format!("OakConstraint{code:04}: {message}"),
    )
}

/// Runs the four validators over the commit from `before_root` to
/// `after_root`.
pub(crate) fn validate(before_root: NodeState<'_>, after_root: NodeState<'_>) -> EditResult<()> {
    let registry = NodeTypeRegistry::new(&after_root)?;
    let validators = Validators {
        registry: &registry,
        after_root: &after_root,
    };
    walk(before_root, after_root, |node| validators.visit(node))
}

struct Validators<'state, 'provider> {
    /// The after state's registry, for `isNodeType`.
    registry: &'state NodeTypeRegistry<'provider>,
    after_root: &'state NodeState<'provider>,
}

/// One node of the diff, as the validators read it.
struct Visited<'node> {
    path: &'node ContentPath,
    before: Option<Item>,
    after: Item,
}

impl Visited<'_> {
    fn is_new(&self) -> bool {
        self.before.is_none()
    }

    fn name(&self) -> &str {
        self.path.name().unwrap_or_default()
    }

    /// `UserUtil.getType` of the node after the commit.
    fn kind(&self) -> Option<AuthorizableKind> {
        AuthorizableKind::of_primary(self.after.primary_type.as_deref())
    }
}

impl Validators<'_, '_> {
    fn visit(&self, node: &DiffNode<'_>) -> EditResult<Descend> {
        let before = match &node.before {
            Some(state) => Some(Item::of_state(state)?),
            None => None,
        };
        let Some(after) = &node.after else {
            let before = before.unwrap_or_else(|| unreachable!("a reported node exists somewhere"));
            return deleted(&node.path, &before);
        };
        let visited = Visited {
            path: &node.path,
            before,
            after: Item::of_state(after)?,
        };
        if !node.path.is_root() {
            self.check_node(node, &visited)?;
        }
        if let Some(before) = &visited.before
            && before.primary_type != visited.after.primary_type
        {
            self.check_primary_type_change(node, &visited, before)?;
        }
        self.check_properties(&visited)?;
        Ok(Descend::Into)
    }

    /// The checks the parent's validators make in `childNodeAdded` or
    /// `childNodeChanged`, in the providers' order.
    fn check_node(&self, node: &DiffNode<'_>, visited: &Visited<'_>) -> EditResult<()> {
        let path = visited.path;
        if visited.is_new()
            && let Some(kind) = visited.kind()
        {
            self.validate_authorizable(node, visited, kind)?;
        }
        if self.is_cache_named(&visited.after, visited.name())?
            || visited
                .before
                .as_ref()
                .map(|before| self.is_cache_named(before, visited.name()))
                .transpose()?
                .unwrap_or(false)
        {
            return Err(cache_violation(path));
        }
        self.check_token_node(visited)
    }

    /// `UserValidator.validateAuthorizable`: the hierarchy (28, 29), the
    /// principal (26), then a system user's password (32, 33).
    fn validate_authorizable(
        &self,
        node: &DiffNode<'_>,
        visited: &Visited<'_>,
        kind: AuthorizableKind,
    ) -> EditResult<()> {
        let path = visited.path;
        let root = match kind {
            AuthorizableKind::User => USERS_PATH,
            AuthorizableKind::SystemUser => SYSTEM_USERS_PATH,
            AuthorizableKind::Group => GROUPS_PATH,
        };
        if !is_descendant(root, path) {
            return Err(violation(
                28,
                path,
                format!("Attempt to create user/group outside of configured scope {root}"),
            ));
        }
        check_ancestors(self.after_root, path)?;
        if visited.after.text(PRINCIPAL_NAME).is_none() {
            return Err(violation(
                26,
                path,
                "Mandatory property rep:principalName missing.",
            ));
        }
        if kind == AuthorizableKind::SystemUser {
            if visited.after.text(PASSWORD).is_some() {
                return Err(violation(
                    32,
                    path,
                    "Attempt to set password with system user.",
                ));
            }
            let has_password_node = match &node.after {
                Some(state) => state.child_node(PASSWORD_NODE)?.is_some(),
                None => false,
            };
            if has_password_node {
                return Err(violation(
                    33,
                    path,
                    "Attempt to add rep:pwd node to a system user.",
                ));
            }
        }
        Ok(())
    }

    /// `TokenValidator.childNodeAdded` / `childNodeChanged`: a token node
    /// (exactly `rep:Token`, before or after) is the token provider's
    /// (63); a `.tokens` node must be below the users root (64) under a
    /// `rep:User` (68).
    fn check_token_node(&self, visited: &Visited<'_>) -> EditResult<()> {
        let path = visited.path;
        let token = visited.after.is_primary(TOKEN_TYPE)
            || visited
                .before
                .as_ref()
                .is_some_and(|before| before.is_primary(TOKEN_TYPE));
        if token {
            return Err(token_commit(path));
        }
        if visited.name() != TOKENS_NAME {
            return Ok(());
        }
        if !is_descendant(USERS_PATH, path) {
            return Err(violation(
                64,
                path,
                format!(
                    "Attempt to create a token (or it's parent) outside of configured scope {path}"
                ),
            ));
        }
        let parent = path.parent().unwrap_or_else(ContentPath::root);
        let parent_type =
            match crate::writer::content_edit::snapshot::node_at(*self.after_root, &parent)? {
                Some(state) => state.template()?.primary_type.clone(),
                None => None,
            };
        if parent_type.as_deref() != Some(USER_TYPE) {
            return Err(violation(68, path, "Invalid location of .tokens node."));
        }
        Ok(())
    }

    /// The `jcr:primaryType` change, as `propertyChanged` sees it:
    /// `UserValidator` validates a node now of an authorizable type as
    /// added; `TokenValidator` refuses a change to `rep:Token` (62) and a
    /// `.tokens` node's change away from `rep:Unstructured` (69).
    fn check_primary_type_change(
        &self,
        node: &DiffNode<'_>,
        visited: &Visited<'_>,
        before: &Item,
    ) -> EditResult<()> {
        let path = visited.path;
        if let Some(kind) = visited.kind() {
            self.validate_authorizable(node, visited, kind)?;
        }
        if visited.after.is_primary(TOKEN_TYPE) {
            return Err(violation(
                62,
                path,
                "Changing primary type of existing node to the reserved token node type.",
            ));
        }
        if visited.name() == TOKENS_NAME && before.is_primary(TOKENS_TYPE) {
            return Err(violation(
                69,
                path,
                "Cannot change the primary type of an existing .tokens node.",
            ));
        }
        Ok(())
    }

    /// `CacheValidatorProvider.isCache`: named `rep:cache` or of type
    /// `rep:Cache`.
    fn is_cache(&self, item: &Item) -> EditResult<bool> {
        Ok(item.is_of_type(self.registry, CACHE_TYPE)?)
    }

    fn is_cache_named(&self, item: &Item, name: &str) -> EditResult<bool> {
        Ok(name == CACHE_NAME || self.is_cache(item)?)
    }

    /// `propertyAdded`, `propertyChanged` and `propertyDeleted` of the
    /// validators the parent returned for this node.
    fn check_properties(&self, visited: &Visited<'_>) -> EditResult<()> {
        let path = visited.path;
        let cache = !path.is_root() && self.is_cache_named(&visited.after, visited.name())?;
        for (name, after) in &visited.after.properties {
            let before = visited
                .before
                .as_ref()
                .and_then(|before| before.property(name));
            match before {
                None => property_added(visited, name, after, cache)?,
                Some(before) if before != after => {
                    property_changed(visited, name, after, cache)?;
                }
                Some(_) => {}
            }
        }
        if let Some(before) = &visited.before {
            for (name, _) in &before.properties {
                if visited.after.property(name).is_none() {
                    property_deleted(visited, name)?;
                }
            }
        }
        Ok(())
    }
}

/// `UserValidator.childNodeDeleted`: the administrator may not go;
/// another authorizable ends the descent, anything else is entered.
fn deleted(path: &ContentPath, before: &Item) -> EditResult<Descend> {
    let Some(kind) = AuthorizableKind::of_primary(before.primary_type.as_deref()) else {
        return Ok(Descend::Into);
    };
    if kind == AuthorizableKind::User && authorizable_id(path, before) == ADMIN_ID {
        return Err(violation(27, path, "The admin user cannot be removed."));
    }
    Ok(Descend::Skip)
}

/// `UserUtil.getAuthorizableId`.
fn authorizable_id(path: &ContentPath, item: &Item) -> String {
    item.text(AUTHORIZABLE_ID)
        .unwrap_or_else(|| unescape_illegal_jcr_characters(path.name().unwrap_or_default()))
}

/// `Text.isDescendant(root, path)`: strictly below `root`.
fn is_descendant(root: &str, path: &ContentPath) -> bool {
    path.as_str()
        .strip_prefix(root)
        .is_some_and(|rest| rest.len() > 1 && rest.starts_with('/'))
}

/// Code 29: every ancestor below the root is a `rep:AuthorizableFolder`.
fn check_ancestors(after_root: &NodeState<'_>, path: &ContentPath) -> EditResult<()> {
    let mut ancestor = path.parent();
    while let Some(current) = ancestor {
        if current.is_root() {
            break;
        }
        let state = crate::writer::content_edit::snapshot::node_at(*after_root, &current)?;
        let primary = match &state {
            Some(state) => state.template()?.primary_type.clone(),
            None => None,
        };
        if primary.as_deref() != Some(FOLDER_TYPE) {
            return Err(violation(
                29,
                path,
                "Cannot create user/group: Intermediate folders must be of type \
                 rep:AuthorizableFolder.",
            ));
        }
        ancestor = current.parent();
    }
    Ok(())
}

/// `propertyAdded` of the four validators.
fn property_added(
    visited: &Visited<'_>,
    name: &str,
    after: &TypedProperty,
    cache: bool,
) -> EditResult<()> {
    let path = visited.path;
    if visited.kind().is_some() {
        if name == DISABLED && is_admin_user(visited) {
            return Err(violation(20, path, "Admin user cannot be disabled."));
        }
        if name == UUID && !is_valid_uuid(visited, after) {
            return Err(violation(
                21,
                path,
                format!("Invalid jcr:uuid for authorizable {}", visited.name()),
            ));
        }
    }
    if cache {
        return Err(cache_violation(path));
    }
    if name == TOKEN_KEY || name == TOKEN_EXPIRY {
        // `verifyCommitInfo` throws before code 60 is reached.
        return Err(token_commit(path));
    }
    if name == EXTERNAL_PRINCIPAL_NAMES {
        return Err(external_principal_names(path));
    }
    if name == EXTERNAL_ID {
        if !visited.is_new() {
            return Err(external_id(path));
        }
        if after.is_multiple() || !matches!(after.values().first(), Some(TypedValue::String(_))) {
            return Err(violation(
                75,
                path,
                "Property 'rep:externalId' may only have a single value of type STRING.",
            ));
        }
    }
    Ok(())
}

/// `propertyChanged` of the four validators.
fn property_changed(
    visited: &Visited<'_>,
    name: &str,
    after: &TypedProperty,
    cache: bool,
) -> EditResult<()> {
    let path = visited.path;
    if let Some(kind) = visited.kind() {
        if name == PRINCIPAL_NAME || name == AUTHORIZABLE_ID {
            return Err(violation(
                22,
                path,
                format!(
                    "Authorizable property {name} may not be altered after user/group creation."
                ),
            ));
        }
        if name == UUID && !is_valid_uuid(visited, after) {
            return Err(violation(
                23,
                path,
                format!("Invalid jcr:uuid for authorizable {}", visited.name()),
            ));
        }
        if name == PASSWORD && kind.is_user() && is_plain_text_password(after) {
            return Err(violation(24, path, "Password may not be plain text."));
        }
    }
    if cache {
        return Err(cache_violation(path));
    }
    if name == TOKEN_KEY {
        return Err(violation(
            61,
            path,
            format!("Attempt to change reserved token property {name}"),
        ));
    }
    if name == TOKEN_EXPIRY {
        return Err(token_commit(path));
    }
    if name == EXTERNAL_PRINCIPAL_NAMES {
        return Err(external_principal_names(path));
    }
    if name == EXTERNAL_ID {
        return Err(external_id(path));
    }
    Ok(())
}

/// `propertyDeleted` of the validators that check one.
fn property_deleted(visited: &Visited<'_>, name: &str) -> EditResult<()> {
    let path = visited.path;
    if visited.kind().is_some() && [PASSWORD, PRINCIPAL_NAME, AUTHORIZABLE_ID].contains(&name) {
        return Err(violation(
            25,
            path,
            format!("Authorizable property {name} may not be removed."),
        ));
    }
    if name == EXTERNAL_PRINCIPAL_NAMES {
        return Err(external_principal_names(path));
    }
    if name == EXTERNAL_ID {
        if visited.after.property(EXTERNAL_PRINCIPAL_NAMES).is_some() {
            return Err(violation(
                73,
                path,
                "Property 'rep:externalId' cannot be removed as long as \
                 'rep:externalPrincipalNames' is present.",
            ));
        }
        return Err(external_id(path));
    }
    Ok(())
}

/// `ExternalIdentityValidator.checkIsSystem` (70).
fn external_principal_names(path: &ContentPath) -> EditError {
    violation(
        70,
        path,
        "Attempt to create, modify or remove the system property 'rep:externalPrincipalNames'",
    )
}

/// `protectExternalId` for a session that is no system principal (74).
fn external_id(path: &ContentPath) -> EditError {
    violation(
        74,
        path,
        "Attempt to add, modify or remove the system maintained property 'rep:externalId'.",
    )
}

/// `CacheValidator.checkValidCommit` (34).
fn cache_violation(path: &ContentPath) -> EditError {
    violation(
        34,
        path,
        "Attempt to create or change the system maintained cache.",
    )
}

/// `TokenValidator.verifyCommitInfo` (63): no commit of froe's is the
/// token provider's.
fn token_commit(path: &ContentPath) -> EditError {
    violation(
        63,
        path,
        "Attempt to manually create or change a token node or it's parent.",
    )
}

/// `UserValidator.isAdminUser`: exactly `rep:User`, with the ID `admin`.
fn is_admin_user(visited: &Visited<'_>) -> bool {
    visited.after.is_primary(USER_TYPE) && authorizable_id(visited.path, &visited.after) == ADMIN_ID
}

/// `UserValidator.isValidUUID`: the value is the content ID of the
/// authorizable's ID.
fn is_valid_uuid(visited: &Visited<'_>, uuid: &TypedProperty) -> bool {
    let value = if uuid.is_multiple() {
        None
    } else {
        uuid.values()
            .first()
            .and_then(crate::writer::content_edit::access_control::value_text)
    };
    value.as_deref()
        == Some(content_identifier(&authorizable_id(visited.path, &visited.after)).as_str())
}

/// `PasswordUtil.isPlainTextPassword` (`extractAlgorithm`): plain unless
/// the text starts with `{`, has its first `}` after it with something
/// following, and names between them an algorithm the JDK provides — a
/// `SecretKeyFactory` for a name starting with `PBKDF2`, a
/// `MessageDigest` otherwise.
fn is_plain_text_password(password: &TypedProperty) -> bool {
    let Some(text) = password
        .values()
        .first()
        .and_then(crate::writer::content_edit::access_control::value_text)
    else {
        return true;
    };
    let Some(rest) = text.strip_prefix('{') else {
        return true;
    };
    let Some(end) = rest.find('}') else {
        return true;
    };
    if end + 1 >= rest.len() {
        return true;
    }
    let algorithm = &rest[..end];
    let known = if algorithm.starts_with("PBKDF2") {
        PBKDF2_ALGORITHMS
    } else {
        DIGEST_ALGORITHMS
    };
    !known.contains(&algorithm.to_ascii_uppercase().as_str())
}
