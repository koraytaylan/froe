//! `UserManager.createUser`, `createSystemUser` and `createGroup`
//! (`write-user-management.md` §2.2–§2.7).
//!
//! The order is Oak's: the ID and the principal are checked against the
//! committed state (§2.2), the system user's path is checked (§2.3), the
//! node name is drawn, the folders are created with `TreeUtil.addChild`'s
//! three-argument form, a colliding folder is descended into and a
//! colliding name suffixed, the node is added with its autocreated items,
//! then `rep:authorizableId`, `jcr:uuid` (the content ID),
//! `rep:principalName`, the password, and `AccessControlAction`'s entry —
//! `jcr:all` for a user other than `admin` and `anonymous`, `jcr:read` for
//! a group, nothing for a system user (§1.3, §2.7).

use std::collections::HashSet;

use crate::writer::content_edit::model::{
    AccessControlEntry, ContentPath, CreationPins, Password, TypedProperty, TypedValue,
    validate_item_name,
};
use crate::writer::content_edit::problem::{EditError, EditResult};
use crate::writer::content_edit::session::values::GeneratedKind;
use crate::writer::content_edit::system::SessionPath;
use crate::writer::content_edit::tree::{EditTree, NodeView};

use super::content_identifier::content_identifier;
use super::password::stored_password;
use super::{
    ADMIN_ID, ANONYMOUS_ID, AUTHORIZABLE_ID, AuthorizableKind, Created, EVERYONE, FOLDER_TYPE,
    GROUPS_PATH, PASSWORD, PRINCIPAL_NAME, SYSTEM_RELATIVE_PATH, USERS_PATH, UUID, UserEventKind,
    api_refusal, find_committed, find_committed_principal, string, unescape_illegal_jcr_characters,
};

/// `RandomAuthorizableNodeName`'s alphabet, in index order (§1.2).
const NODE_NAME_ALPHABET: &[u8; 64] =
    b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-_";

/// `RandomAuthorizableNodeName`'s configured length (§1.2).
const NODE_NAME_LENGTH: usize = 21;

/// `defaultDepth` (§1.1).
const DEFAULT_DEPTH: usize = 1;

/// One creation call's arguments.
pub(super) struct Request<'request> {
    pub(super) id: &'request str,
    pub(super) kind: AuthorizableKind,
    pub(super) principal: &'request str,
    pub(super) intermediate_path: Option<&'request str>,
    pub(super) password: Option<&'request Password>,
    pub(super) pins: &'request CreationPins,
}

/// Creates the authorizable `request` describes.
pub(super) fn create(tree: &mut EditTree<'_>, request: &Request<'_>) -> EditResult<()> {
    check_valid_id(tree, request.id)?;
    check_valid_principal(tree, request)?;
    let mapped;
    let intermediate_path = match request.kind {
        AuthorizableKind::SystemUser => Some(system_relative_path(request)?),
        AuthorizableKind::User | AuthorizableKind::Group => {
            mapped = mapped_intermediate_path(tree, request)?;
            mapped.as_deref()
        }
    };
    // `None` for a name the operation fixes; otherwise generated, with the
    // path a reused name was generated for.
    let (node_name, generated) = match &request.pins.node_name {
        Some(pinned) => (pinned.clone(), None),
        None => match tree.session_values().pinned_node_name() {
            Some((name, generated_for)) => (name, Some(Some(generated_for))),
            None => (random_node_name()?, Some(None)),
        },
    };
    let root = ContentPath::parse(if request.kind == AuthorizableKind::Group {
        GROUPS_PATH
    } else {
        USERS_PATH
    })
    .unwrap_or_else(|_| ContentPath::root());
    let elements = folder_elements(&node_name, intermediate_path, &root, request.id)?;
    let folder = create_folders(tree, &root, &elements)?;
    let folder = descend_colliding_folders(tree, folder, &node_name)?;
    let name = free_name(tree, &folder, &node_name)?;
    let identifier = content_identifier(request.id);
    let path = tree.add_autocreated_child(
        &folder,
        &name,
        request.kind.primary_type(),
        &supplied_items(request, &identifier),
    )?;
    let values = tree.session_values();
    if let Some(generated_for) = generated {
        values.node_name(&path, &node_name, generated_for.as_ref());
    }
    values.derived(&path, UUID, GeneratedKind::Identifier, &identifier);
    tree.write_property(&path, PRINCIPAL_NAME, Some(string(request.principal)))?;
    if let Some(password) = request.password {
        let hash = stored_password(password, tree.session_values(), &path)?;
        tree.write_property(&path, PASSWORD, Some(string(&hash)))?;
    }
    access_control_action(tree, request, &path)?;
    let flushes = tree.flushes();
    let state = tree.user_state();
    state.created.push(Created {
        content_identifier: identifier,
        principal: request.principal.to_owned(),
        path: path.clone(),
        flushes,
    });
    state.report(
        UserEventKind::Created,
        request.id,
        &path,
        Some(request.kind.name().to_owned()),
    );
    Ok(())
}

/// `checkValidId` (§2.2): not empty, and no committed authorizable with
/// the same content ID. One created earlier in this session is invisible
/// to Oak's lookup; the commit would then fail the unique `uuid` index.
fn check_valid_id(tree: &mut EditTree<'_>, id: &str) -> EditResult<()> {
    if id.is_empty() {
        return Err(api_refusal(id, "IllegalArgumentException: Invalid ID "));
    }
    let identifier = content_identifier(id);
    // `getAuthorizable(id)`: a query, which flushes pending changes.
    tree.query()?;
    if let Some(existing) = find_committed(tree, &identifier)? {
        return Err(api_refusal(
            existing.path.as_str(),
            format!("AuthorizableExistsException: User or Group for '{id}' already exists"),
        ));
    }
    if let Some(created) = live_creation(tree, |created| created.content_identifier == identifier)?
    {
        return Err(duplicate(&created, UUID, &identifier));
    }
    Ok(())
}

/// `checkValidPrincipal` (§2.2).
fn check_valid_principal(tree: &mut EditTree<'_>, request: &Request<'_>) -> EditResult<()> {
    let principal = request.principal;
    if principal.is_empty() {
        return Err(api_refusal(
            request.id,
            "IllegalArgumentException: Principal may not be null nor having empty name.",
        ));
    }
    if request.kind != AuthorizableKind::Group && principal == EVERYONE {
        return Err(api_refusal(
            request.id,
            "IllegalArgumentException: 'everyone' is a reserved group principal name.",
        ));
    }
    tree.query()?;
    if let Some(existing) = find_committed_principal(tree, principal)? {
        return Err(api_refusal(
            existing.path.as_str(),
            format!("AuthorizableExistsException: Authorizable for '{principal}' already exists: "),
        ));
    }
    if let Some(created) = live_creation(tree, |created| created.principal == principal)? {
        return Err(duplicate(&created, PRINCIPAL_NAME, principal));
    }
    Ok(())
}

/// An authorizable created earlier in this tree that `matches` and still
/// exists.
fn live_creation(
    tree: &EditTree<'_>,
    matches: impl Fn(&Created) -> bool,
) -> EditResult<Option<Created>> {
    for created in &tree.user_state_view().created {
        if matches(created) && super::authorizable_at(tree, &created.path)?.is_some() {
            return Ok(Some(created.clone()));
        }
    }
    Ok(None)
}

/// **R-um-duplicate**: Oak's creation passes, and the commit fails the
/// unique index of `property` (§6.3).
fn duplicate(created: &Created, property: &str, value: &str) -> EditError {
    EditError::rule(
        "R-um-duplicate",
        created.path.as_str(),
        format!(
            "OakConstraint0030: Uniqueness constraint violated property [{property}] having \
             value {value}: an authorizable created earlier in the batch holds it"
        ),
    )
}

/// `namePathMapper.getOakPath(intermediatePath)`, which `createUser` and
/// `createGroup` apply first (`createSystemUser` does not): `None` — the
/// default structure — where it is `null`, an identifier path resolved by
/// `IdentifierManager.getPath`.
fn mapped_intermediate_path(
    tree: &EditTree<'_>,
    request: &Request<'_>,
) -> EditResult<Option<String>> {
    let Some(path) = request.intermediate_path else {
        return Ok(None);
    };
    let Some(root) = tree.stored_view(&ContentPath::root())? else {
        return Ok(Some(path.to_owned()));
    };
    Ok(
        match crate::writer::content_edit::system::session_oak_path(&root, path)? {
            SessionPath::Oak(oak_path) => Some(oak_path),
            SessionPath::Null => None,
            SessionPath::Identifier(identifier) => {
                identifier_path(tree, &identifier, request.id)?.map(|path| path.as_str().to_owned())
            }
        },
    )
}

/// `IdentifierManager.getPath(identifier)`: an absolute path is walked
/// from the root; otherwise the part before the first `/` must be a UUID
/// (`IllegalArgumentException` otherwise), found through the `uuid` index
/// — the query re-reads the node, so one no longer carrying it is no
/// result — and the rest walked as child names. Each step is
/// `getChildNode`, whose `checkValidName` rejects an empty element.
/// `None` where nothing exists.
fn identifier_path(
    tree: &EditTree<'_>,
    identifier: &str,
    id: &str,
) -> EditResult<Option<ContentPath>> {
    let (mut path, rest) = if let Some(absolute) = identifier.strip_prefix('/') {
        (ContentPath::root(), absolute)
    } else {
        let (uuid, rest) = identifier.split_once('/').unwrap_or((identifier, ""));
        if !crate::writer::content_edit::hooks::is_valid_uuid(uuid) {
            return Err(api_refusal(
                id,
                format!("IllegalArgumentException: Not a valid identifier '{identifier}'"),
            ));
        }
        let carrying = super::committed_paths(tree, "uuid", UUID, uuid)?
            .into_iter()
            .find(|path| {
                matches!(
                    tree.property(path, UUID).ok().flatten().as_ref().and_then(|uuid| uuid.values().first().cloned()),
                    Some(TypedValue::String(stored)) if stored == uuid
                )
            });
        let Some(path) = carrying else {
            return Ok(None);
        };
        (path, rest)
    };
    for element in path_elements(rest) {
        if element.is_empty() {
            return Err(api_refusal(id, "IllegalArgumentException: Invalid name: "));
        }
        path = path.stored_child(element);
    }
    Ok(tree.exists(&path)?.then_some(path))
}

/// `PathUtils.elements` of a relative path: split at `/`, a trailing `/`
/// giving no last element.
fn path_elements(path: &str) -> Vec<&str> {
    if path.is_empty() {
        return Vec::new();
    }
    let mut elements: Vec<&str> = path.split('/').collect();
    if path.ends_with('/') {
        elements.pop();
    }
    elements
}

/// `UserProvider.createSystemUser`'s path (§2.3): `system` by default, or
/// a path that starts — as a string — with `system` or
/// `/home/users/system`.
fn system_relative_path<'request>(request: &Request<'request>) -> EditResult<&'request str> {
    let Some(path) = request.intermediate_path else {
        return Ok(SYSTEM_RELATIVE_PATH);
    };
    if path.starts_with(SYSTEM_RELATIVE_PATH)
        || path.starts_with(&format!("{USERS_PATH}/{SYSTEM_RELATIVE_PATH}"))
    {
        Ok(path)
    } else {
        Err(api_refusal(
            request.id,
            "ConstraintViolationException: System users must be located in the 'system' \
             subtree of the user root.",
        ))
    }
}

/// `RandomAuthorizableNodeName.generateNodeName`: 21 characters, each
/// uniform over the 64-character alphabet.
fn random_node_name() -> EditResult<String> {
    let mut bytes = [0u8; NODE_NAME_LENGTH];
    crate::writer::identifier_generator::random_bytes(&mut bytes)?;
    Ok(bytes
        .iter()
        .map(|byte| char::from(NODE_NAME_ALPHABET[usize::from(byte & 63)]))
        .collect())
}

/// `getFolderPath` (§2.3): the folder elements below the authorizable root
/// — the default structure (the name's first character, `defaultDepth`
/// deep) without an intermediate path, the path's own elements otherwise.
fn folder_elements(
    node_name: &str,
    intermediate_path: Option<&str>,
    root: &ContentPath,
    id: &str,
) -> EditResult<Vec<String>> {
    let root_text = root.as_str();
    let relative: Vec<u16> = match intermediate_path {
        None | Some("") => return Ok(default_folders(node_name)),
        Some(path) if path == root_text => return Ok(default_folders(node_name)),
        Some(path) if path.starts_with('/') => {
            if !path.starts_with(root_text) {
                return Err(api_refusal(
                    id,
                    format!(
                        "ConstraintViolationException: Attempt to create authorizable at \
                         '{path}' outside of the configured root '{root_text}'"
                    ),
                ));
            }
            // `substring(authRoot.length() + 1)`: one UTF-16 unit past the
            // root, whatever it is — the high half of a supplementary
            // character included, which leaves the low half behind.
            path[root_text.len()..].encode_utf16().skip(1).collect()
        }
        Some(path) => path.encode_utf16().collect(),
    };
    // `root.getTree(authRoot + "/" + relative)` walks `PathUtils.elements`:
    // a trailing `/` adds nothing; an empty element fails `getChildNode`'s
    // `checkValidName`.
    let elements: Vec<String> = unit_elements(&relative)
        .into_iter()
        .map(crate::java_name::name_of_units)
        .collect();
    for element in &elements {
        if element.is_empty() {
            return Err(api_refusal(id, "IllegalArgumentException: Invalid name: "));
        }
        if element != "." && element != ".." {
            // A lone surrogate passes `isValidLocalName` as `?` passes
            // here: the stored form is what is checked.
            let stored = crate::java_name::stored_form(element);
            validate_item_name(&stored).map_err(|reason| {
                api_refusal(
                    id,
                    format!(
                        "RepositoryException: the intermediate path element {stored:?} {reason}"
                    ),
                )
            })?;
        }
    }
    Ok(elements)
}

/// `PathUtils.elements` over UTF-16 units: split at `/`, a trailing `/`
/// giving no last element. A cut leaves a lone surrogate only in the
/// first element, which [`crate::java_name::name_of_units`] carries as a
/// Java-only name ([`EditTree::settle_java_names`]).
fn unit_elements(units: &[u16]) -> Vec<&[u16]> {
    const SLASH: u16 = b'/' as u16;
    if units.is_empty() {
        return Vec::new();
    }
    let mut elements: Vec<&[u16]> = units.split(|unit| *unit == SLASH).collect();
    if units.last() == Some(&SLASH) {
        elements.pop();
    }
    elements
}

/// The default structure: `defaultDepth` folders, each one character more
/// of the unescaped name (the last character again when it is shorter).
fn default_folders(node_name: &str) -> Vec<String> {
    let hint: Vec<char> = unescape_illegal_jcr_characters(node_name).chars().collect();
    let mut segment = String::new();
    let mut folders = Vec::with_capacity(DEFAULT_DEPTH);
    for index in 0..DEFAULT_DEPTH {
        if let Some(character) = hint.get(index).or(hint.last()) {
            segment.push(*character);
        }
        folders.push(
            crate::writer::content_edit::access_control::escape_illegal_jcr_characters(&segment),
        );
    }
    folders
}

/// `createFolderNodes` (§2.3): from the deepest existing node on the way
/// to the folder, `Utils.getOrAddTree` — `..` goes up, `.` stays, an
/// existing child is entered whatever its type, a missing one is added as
/// a `rep:AuthorizableFolder`.
fn create_folders(
    tree: &mut EditTree<'_>,
    root: &ContentPath,
    elements: &[String],
) -> EditResult<ContentPath> {
    let full: Vec<&str> = root
        .segments()
        .chain(elements.iter().map(String::as_str))
        .collect();
    let mut folder = ContentPath::root();
    let mut position = 0;
    while let Some(element) = full.get(position) {
        let child = folder.stored_child(element);
        if *element == "." || *element == ".." || !tree.exists(&child)? {
            break;
        }
        folder = child;
        position += 1;
    }
    for element in &full[position..] {
        match *element {
            "." => {}
            ".." => {
                // `tree.getParent()` of the root: `checkState` fails.
                folder = folder.parent().ok_or_else(|| {
                    EditError::rule(
                        "R-um-api",
                        root.as_str(),
                        "IllegalStateException: root tree does not have a parent",
                    )
                })?;
            }
            name => {
                let child = folder.stored_child(name);
                folder = if tree.exists(&child)? {
                    child
                } else {
                    tree.add_typed_child(&folder, name, FOLDER_TYPE)?
                };
            }
        }
    }
    Ok(folder)
}

const MAX_COLLIDING_FOLDER_DEPTH: usize = 256;

/// The collision descent of `createFolderNodes`: while the folder has a
/// child of the node's name that is itself a folder, go into it.
fn descend_colliding_folders(
    tree: &EditTree<'_>,
    mut folder: ContentPath,
    node_name: &str,
) -> EditResult<ContentPath> {
    let mut visited_records = HashSet::new();
    if let Some(NodeView::Stored(state)) = tree.view(&folder)? {
        visited_records.insert(state.record_identifier());
    }
    for _ in 0..MAX_COLLIDING_FOLDER_DEPTH {
        let child = folder.stored_child(node_name);
        if let Some(NodeView::Stored(state)) = tree.view(&child)?
            && !visited_records.insert(state.record_identifier())
        {
            return Err(EditError::Store(crate::Error::InvalidFormat {
                details: format!(
                    "node record {} is contained in its own subtree; the node records form a \
                     cycle",
                    state.record_identifier()
                ),
            }));
        }
        match tree.item(&child)? {
            Some(item) if item.primary_type.as_deref() == Some(FOLDER_TYPE) => folder = child,
            _ => return Ok(folder),
        }
    }
    Err(EditError::Store(crate::Error::InvalidFormat {
        details: format!(
            "authorizable folder collision descent at {folder} exceeds \
             {MAX_COLLIDING_FOLDER_DEPTH} levels"
        ),
    }))
}

/// The node's name: `node_name`, or with the smallest suffix from 1 that
/// is free.
fn free_name(tree: &EditTree<'_>, folder: &ContentPath, node_name: &str) -> EditResult<String> {
    if !tree.exists(&folder.stored_child(node_name))? {
        return Ok(node_name.to_owned());
    }
    let mut suffix: u64 = 1;
    loop {
        let candidate = format!("{node_name}{suffix}");
        if !tree.exists(&folder.stored_child(&candidate))? {
            return Ok(candidate);
        }
        suffix += 1;
    }
}

/// The items the creation writes in place of autocreated ones:
/// `rep:authorizableId`, `jcr:uuid` (the content ID, which overwrites the
/// random one), and the pinned `jcr:created` and `jcr:createdBy`.
fn supplied_items(request: &Request<'_>, identifier: &str) -> Vec<(String, TypedProperty)> {
    let mut supplied = vec![
        (AUTHORIZABLE_ID.to_owned(), string(request.id)),
        (UUID.to_owned(), string(identifier)),
    ];
    if let Some(created) = &request.pins.created {
        supplied.push((
            "jcr:created".to_owned(),
            TypedProperty::single(TypedValue::Date(created.clone())),
        ));
    }
    if let Some(created_by) = &request.pins.created_by {
        supplied.push(("jcr:createdBy".to_owned(), string(created_by)));
    }
    supplied
}

/// `AccessControlAction.onCreate` (§2.7): an allow entry for the new
/// principal on the new node, through the access-control manager.
fn access_control_action(
    tree: &mut EditTree<'_>,
    request: &Request<'_>,
    path: &ContentPath,
) -> EditResult<()> {
    let privilege = match request.kind {
        AuthorizableKind::Group => "jcr:read",
        AuthorizableKind::User if request.id != ADMIN_ID && request.id != ANONYMOUS_ID => "jcr:all",
        AuthorizableKind::User | AuthorizableKind::SystemUser => return Ok(()),
    };
    tree.add_access_control_entry(
        Some(path),
        &AccessControlEntry {
            principal: request.principal.to_owned(),
            allow: true,
            privileges: vec![privilege.to_owned()],
            restrictions: Vec::new(),
        },
    )
}
