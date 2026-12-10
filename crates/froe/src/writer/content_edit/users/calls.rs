//! The calls on an existing authorizable (`write-user-management.md`
//! §2.6, §4): `User.changePassword`, `User.disable`, `Impersonation`'s
//! grant and revoke, `Authorizable.setProperty` / `removeProperty` by
//! relative path, and `Authorizable.remove()`.
//!
//! Each writes through the session's root without the session's checks,
//! as the user manager does; a call that returns `false` or writes nothing
//! is reported, not refused.

use std::rc::Rc;

use crate::content::property::PropertyType;
use crate::java_hash::JavaHashSet;
use crate::writer::content_edit::model::{
    ContentPath, Password, TypedProperty, TypedValue, UserAction, validate_item_name,
};
use crate::writer::content_edit::node_types::{NodeType, PropertyDefinition, type_name};
use crate::writer::content_edit::problem::EditResult;
use crate::writer::content_edit::session::definitions::node_types;
use crate::writer::content_edit::tree::EditTree;

use super::password::stored_password;
use super::{
    AuthorizableKind, DISABLED, EVERYONE, IMPERSONATORS, PASSWORD, UserEventKind, api_refusal,
    find_by_principal, held, resolve, resolve_user, string,
};

/// `NT_REP_AUTHORIZABLE`.
const AUTHORIZABLE_TYPE: &str = "rep:Authorizable";

/// One call on the authorizable `id`.
pub(super) fn apply(tree: &mut EditTree<'_>, id: &str, action: &UserAction) -> EditResult<()> {
    match action {
        UserAction::SetPassword(password) => change_password(tree, id, password),
        UserAction::Disable(reason) => disable(tree, id, reason.as_deref()),
        UserAction::GrantImpersonation(principal) => grant_impersonation(tree, id, principal),
        UserAction::RevokeImpersonation(principal) => revoke_impersonation(tree, id, principal),
        UserAction::SetProperty {
            relative_path,
            property,
        } => set_property(tree, id, relative_path, property),
        UserAction::RemoveProperty { relative_path } => remove_property(tree, id, relative_path),
        UserAction::Remove => remove(tree, id),
        UserAction::CreateUser { .. }
        | UserAction::CreateSystemUser { .. }
        | UserAction::CreateGroup { .. }
        | UserAction::AddMembers(_)
        | UserAction::RemoveMembers(_) => unreachable!("dispatched by users::apply"),
    }
}

/// `User.changePassword(password)` (§2.6): a system user throws; a fresh
/// salt every time for a plaintext password.
fn change_password(tree: &mut EditTree<'_>, id: &str, password: &Password) -> EditResult<()> {
    let user = resolve_user(tree, id)?;
    if user.kind == AuthorizableKind::SystemUser {
        return Err(api_refusal(
            user.path.as_str(),
            "UnsupportedRepositoryOperationException: system user",
        ));
    }
    let hash = stored_password(password, tree.session_values(), &user.path)?;
    tree.write_property(&user.path, PASSWORD, Some(string(&hash)))?;
    Ok(())
}

/// `User.disable(reason)` (§4.2).
fn disable(tree: &mut EditTree<'_>, id: &str, reason: Option<&str>) -> EditResult<()> {
    let user = resolve_user(tree, id)?;
    if user.is_admin() {
        return Err(api_refusal(
            user.path.as_str(),
            "RepositoryException: The administrator account cannot be disabled.",
        ));
    }
    match reason {
        Some(reason) => {
            tree.write_property(&user.path, DISABLED, Some(string(reason)))?;
        }
        None if user.item.property(DISABLED).is_some() => {
            tree.write_property(&user.path, DISABLED, None)?;
        }
        None => tree
            .user_state()
            .report(UserEventKind::NotDisabled, id, &user.path, None),
    }
    Ok(())
}

/// `Impersonation.grantImpersonation(principal)` (§4.3): an invalid
/// principal, the user's own, or one already granted writes nothing.
fn grant_impersonation(tree: &mut EditTree<'_>, id: &str, principal: &str) -> EditResult<()> {
    let user = resolve_user(tree, id)?;
    // The client's `PrincipalManager.getPrincipal(name)`: a query, before
    // `grantImpersonation` reads the user's tree.
    tree.query()?;
    held(tree, id)?;
    let valid =
        is_valid_impersonator(tree, principal)? && user.principal().as_deref() != Some(principal);
    let mut names = impersonators(&user.item.texts(IMPERSONATORS));
    if valid && names.insert(principal.to_owned()) {
        write_impersonators(tree, &user.path, &names)
    } else {
        tree.user_state().report(
            UserEventKind::ImpersonationNotGranted,
            id,
            &user.path,
            Some(principal.to_owned()),
        );
        Ok(())
    }
}

/// `Impersonation.revokeImpersonation(principal)` (§4.3): no validation;
/// a name not granted writes nothing.
fn revoke_impersonation(tree: &mut EditTree<'_>, id: &str, principal: &str) -> EditResult<()> {
    let user = resolve_user(tree, id)?;
    let mut names = impersonators(&user.item.texts(IMPERSONATORS));
    if names.remove(principal) {
        write_impersonators(tree, &user.path, &names)
    } else {
        tree.user_state().report(
            UserEventKind::ImpersonationNotRevoked,
            id,
            &user.path,
            Some(principal.to_owned()),
        );
        Ok(())
    }
}

/// `ImpersonationImpl.isValidPrincipal`: the principal exists, is not a
/// group principal, and is not the administrator's.
fn is_valid_impersonator(tree: &EditTree<'_>, principal: &str) -> EditResult<bool> {
    if principal == EVERYONE {
        return Ok(false);
    }
    Ok(match find_by_principal(tree, principal)? {
        Some(authorizable) => {
            authorizable.kind != AuthorizableKind::Group && !authorizable.is_admin()
        }
        None => false,
    })
}

/// `getImpersonatorNames`: a `new HashSet<>()` of the stored names, in
/// stored order.
fn impersonators(stored: &[String]) -> JavaHashSet {
    let mut names = JavaHashSet::new();
    for name in stored {
        names.insert(name.clone());
    }
    names
}

/// `updateImpersonatorNames`: the set as `STRINGS` in its iteration
/// order, or no property when it is empty.
fn write_impersonators(
    tree: &mut EditTree<'_>,
    path: &ContentPath,
    names: &JavaHashSet,
) -> EditResult<()> {
    let value = if names.is_empty() {
        None
    } else {
        Some(
            TypedProperty::multiple(
                PropertyType::String,
                names
                    .iter()
                    .map(|name| TypedValue::String(name.to_owned()))
                    .collect(),
            )
            .unwrap_or_else(|_| unreachable!("every value is a STRING")),
        )
    };
    tree.write_property(path, IMPERSONATORS, value)?;
    Ok(())
}

/// A relative path as `NamePathMapper.getOakPath` normalizes it: `.`
/// dropped, `name/..` collapsed; a leading `..` that is left climbs out of
/// the authorizable.
fn normalized(relative_path: &str) -> Vec<&str> {
    let mut elements: Vec<&str> = Vec::new();
    for element in relative_path.split('/') {
        match element {
            "." => {}
            ".." if elements.last().is_some_and(|last| *last != "..") => {
                elements.pop();
            }
            other => elements.push(other),
        }
    }
    elements
}

/// Where a relative path leads from an authorizable: up `parents` levels
/// (a leading `..` the normalization left), down `intermediate`, to the
/// property `name`.
struct Location {
    parents: usize,
    intermediate: Vec<String>,
    name: String,
}

impl Location {
    /// The node holding the property, from the authorizable at `base`;
    /// `None` above the root.
    fn parent(&self, base: &ContentPath) -> Option<ContentPath> {
        let mut parent = base.clone();
        for _ in 0..self.parents {
            parent = parent.parent()?;
        }
        Some(
            self.intermediate
                .iter()
                .fold(parent, |path, element| path.stored_child(element)),
        )
    }
}

/// The location `relative_path` names from the authorizable at `base`;
/// refused when an element is no name.
fn property_location(base: &ContentPath, relative_path: &str) -> EditResult<Location> {
    let elements = normalized(relative_path);
    let parents = elements
        .iter()
        .take_while(|element| **element == "..")
        .count();
    let rest = &elements[parents..];
    let unresolvable = |details: String| {
        api_refusal(
            base.as_str(),
            format!(
                "RepositoryException: Failed to resolve relative path {relative_path}: {details}"
            ),
        )
    };
    let Some((name, intermediate)) = rest.split_last() else {
        return Err(unresolvable("it names no property".to_owned()));
    };
    for element in rest {
        validate_item_name(element)
            .map_err(|reason| unresolvable(format!("{element:?} {reason}")))?;
    }
    Ok(Location {
        parents,
        intermediate: intermediate
            .iter()
            .map(|element| (*element).to_owned())
            .collect(),
        name: (*name).to_owned(),
    })
}

/// `Authorizable.setProperty(relPath, value)` (§4.1): the intermediate
/// nodes created as bare `nt:unstructured` nodes, the property checked
/// against the parent's definitions — no match or a protected one throws
/// — and stored as given.
fn set_property(
    tree: &mut EditTree<'_>,
    id: &str,
    relative_path: &str,
    property: &TypedProperty,
) -> EditResult<()> {
    let authorizable = resolve(tree, id)?;
    let Location {
        parents,
        intermediate,
        name,
    } = property_location(&authorizable.path, relative_path)?;
    if parents > 0 {
        return Err(api_refusal(
            authorizable.path.as_str(),
            format!(
                "RepositoryException: Relative path {relative_path} outside of scope of {}",
                authorizable.path
            ),
        ));
    }
    // A root flush between these writes disconnects every tree below a
    // folder only its Java name found (`write-user-management.md` §2.3):
    // the one `addChild` just returned (`TreeUtil.addChild`'s existence
    // check), the parent of the next `addChild` (`MutableTree.beforeWrite`),
    // or the tree whose type `checkProtectedProperty` reads.
    let java = authorizable
        .path
        .segments()
        .any(crate::java_name::is_java_only);
    let mut disconnected = false;
    let mut parent = authorizable.path.clone();
    for element in &intermediate {
        let child = parent.stored_child(element);
        if !disconnected && tree.exists(&child)? {
            parent = child;
            continue;
        }
        if disconnected {
            return Err(api_refusal(
                parent.as_str(),
                format!("IllegalStateException: The tree for {parent} does not exist"),
            ));
        }
        let flushes_at_child = java && tree.flushes_at_update(1);
        let flushes_at_type = java && tree.flushes_at_update(2);
        parent = tree.add_typed_child(&parent, element, "nt:unstructured")?;
        if flushes_at_child {
            return Err(api_refusal(parent.as_str(), "AccessDeniedException"));
        }
        disconnected = flushes_at_type;
    }
    if disconnected {
        return Err(api_refusal(
            parent.as_str(),
            format!("RepositoryException: Node at {parent} has no primary type."),
        ));
    }
    let definition = definition_for(
        tree,
        &parent,
        &name,
        property.property_type(),
        property.is_multiple(),
        TypeMatch::Fuzzy,
    )?;
    if definition.protected {
        return Err(api_refusal(
            parent.as_str(),
            format!("ConstraintViolationException: Attempt to set an protected property {name}"),
        ));
    }
    tree.write_property(&parent, &name, Some(property.clone()))?;
    Ok(())
}

/// `Authorizable.removeProperty(relPath)` (§4.1): an absent property
/// reports `false`; one that is no authorizable property — protected, or
/// on the authorizable node without a `rep:Authorizable` declaration —
/// throws. Emptied intermediate nodes stay.
fn remove_property(tree: &mut EditTree<'_>, id: &str, relative_path: &str) -> EditResult<()> {
    let authorizable = resolve(tree, id)?;
    let location = property_location(&authorizable.path, relative_path)?;
    let name = location.name.as_str();
    let existing = match location.parent(&authorizable.path) {
        Some(parent) => tree
            .property(&parent, name)?
            .map(|existing| (parent, existing)),
        None => None,
    };
    let Some((parent, existing)) = existing else {
        tree.user_state().report(
            UserEventKind::PropertyAbsent,
            id,
            &authorizable.path,
            Some(relative_path.to_owned()),
        );
        return Ok(());
    };
    let not_modifiable = || {
        api_refusal(
            parent.as_str(),
            format!(
                "ConstraintViolationException: Property {relative_path} isn't a modifiable \
                 authorizable property"
            ),
        )
    };
    if location.parents > 0 {
        return Err(not_modifiable());
    }
    let definition = definition_for(
        tree,
        &parent,
        name,
        existing.property_type(),
        existing.is_multiple(),
        TypeMatch::Exact,
    )?;
    let declared_by_authorizable = tree
        .registry()
        .get(&definition.declaring_type)?
        .is_some_and(|declaring| declaring.is_node_type(AUTHORIZABLE_TYPE));
    if definition.protected || (parent == authorizable.path && !declared_by_authorizable) {
        return Err(not_modifiable());
    }
    tree.write_property(&parent, name, None)?;
    Ok(())
}

/// Whether a definition must take the property's type exactly.
#[derive(Clone, Copy, PartialEq, Eq)]
enum TypeMatch {
    Fuzzy,
    Exact,
}

/// `ReadOnlyNodeTypeManager.getDefinition(parent, property,
/// exactTypeMatch)` — `EffectiveNodeTypeImpl.getPropertyDefinition`: the
/// first named definition of the same arity (and, exactly, of the same or
/// an undefined type), then the first residual one; none throws.
fn definition_for(
    tree: &EditTree<'_>,
    parent: &ContentPath,
    name: &str,
    property_type: PropertyType,
    multiple: bool,
    type_match: TypeMatch,
) -> EditResult<PropertyDefinition> {
    let (primary, mixins) = tree.types_at(parent)?;
    let types: Vec<Rc<NodeType<'_>>> = node_types(tree.registry(), primary.as_deref(), &mixins)?;
    let required = type_name(property_type);
    let matches = |definition: &PropertyDefinition| {
        let defined = definition.required_type.as_deref().unwrap_or("UNDEFINED");
        definition.multiple == multiple
            && (type_match == TypeMatch::Fuzzy
                || defined.eq_ignore_ascii_case(required)
                || defined.eq_ignore_ascii_case("UNDEFINED"))
    };
    for node_type in &types {
        if let Some(found) = node_type
            .named_property_definitions(name)?
            .into_iter()
            .find(|definition| matches(definition))
        {
            return Ok(found);
        }
    }
    for node_type in &types {
        if let Some(found) = node_type
            .residual_property_definitions()?
            .into_iter()
            .find(|definition| matches(definition))
        {
            return Ok(found);
        }
    }
    Err(api_refusal(
        parent.as_str(),
        format!("ConstraintViolationException: No matching property definition found for {name}"),
    ))
}

/// `Authorizable.remove()` (§4.4): the administrator throws; anything else
/// goes with its whole subtree.
fn remove(tree: &mut EditTree<'_>, id: &str) -> EditResult<()> {
    let authorizable = resolve(tree, id)?;
    if authorizable.is_admin() {
        return Err(api_refusal(
            authorizable.path.as_str(),
            "RepositoryException: The administrator cannot be removed.",
        ));
    }
    tree.remove_tree(&authorizable.path)?;
    tree.user_state()
        .report(UserEventKind::Removed, id, &authorizable.path, None);
    Ok(())
}
