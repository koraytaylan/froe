//! End-to-end tests of access-control edits (`write-access-control.md`):
//! the operations, the validators and `PermissionHook`, through the
//! pipeline over an in-memory store whose type registry is registered by a
//! CND import, with the built-in privileges and a permission store.

mod policies;
mod principal;
mod shapes;
mod store;
mod validator;

use crate::content::property::PropertyType;
use crate::segment::record::RecordIdentifier;
use crate::writer::content_edit::fixture::{Node, operations, write, writer};
use crate::writer::content_edit::pipeline::{StagedBatch, StagedSegments, stage};
use crate::writer::content_edit::problem::{EditError, EditProblem, EditResult};
use crate::writer::content_edit::session::values::SessionValues;
use crate::writer::content_edit::system::tests::{BUILT_INS, MAPPINGS, cnd_line, node};
use crate::writer::memory_segments::MemorySegments;
use crate::writer::record_writer::RecordWriter;

/// The access-control and authorizable types, as `builtin_nodetypes.cnd`
/// declares them.
const ACCESS_CONTROL_TYPES: &str = r"
<jcr='http://www.jcp.org/jcr/1.0'>
<nt='http://www.jcp.org/jcr/nt/1.0'>
<mix='http://www.jcp.org/jcr/mix/1.0'>
<rep='internal'>

[rep:AccessControllable] mixin
  + rep:policy (rep:Policy) protected IGNORE
[rep:RepoAccessControllable] mixin
  + rep:repoPolicy (rep:Policy) protected IGNORE
[rep:Policy] abstract
[rep:ACL] > rep:Policy orderable
  + * (rep:ACE) = rep:GrantACE protected IGNORE
[rep:ACE]
  - rep:principalName (STRING) protected mandatory IGNORE
  - rep:privileges (NAME) protected mandatory multiple IGNORE
  - rep:nodePath (PATH) protected IGNORE
  - rep:glob (STRING) protected IGNORE
  - * (UNDEFINED) protected IGNORE
  + rep:restrictions (rep:Restrictions) = rep:Restrictions protected IGNORE
[rep:GrantACE] > rep:ACE
[rep:DenyACE] > rep:ACE
[rep:Restrictions]
  - * (UNDEFINED) protected IGNORE
  - * (UNDEFINED) protected multiple IGNORE

[rep:PrincipalBasedMixin] mixin
  + rep:principalPolicy (rep:PrincipalPolicy) protected IGNORE
[rep:PrincipalPolicy] > rep:Policy orderable
  - rep:principalName (STRING) protected mandatory IGNORE
  + * (rep:PrincipalEntry) = rep:PrincipalEntry protected IGNORE
[rep:PrincipalEntry]
  - rep:effectivePath (PATH) protected mandatory IGNORE
  - rep:privileges (NAME) multiple protected mandatory IGNORE
  + rep:restrictions (rep:Restrictions) = rep:Restrictions protected IGNORE

[rep:Permissions]
  - * (UNDEFINED) protected IGNORE
  - * (UNDEFINED) protected multiple IGNORE
  + * (rep:Permissions) = rep:Permissions protected IGNORE

[rep:Authorizable] abstract
  - rep:principalName (STRING) protected
  - * (UNDEFINED)
  + * (nt:base) = nt:unstructured VERSION
[rep:User] > rep:Authorizable
[rep:SystemUser] > rep:User
";

/// The principal of the system user the fixture holds.
pub(super) const SERVICE: &str = "froe-service";

/// Where the system user lives.
pub(super) const SERVICE_PATH: &str = "/home/users/system/sling/service";

/// The permission root.
pub(super) const STORE: &str = "/jcr:system/rep:permissionStore/default";

/// The privilege store: the 21 built-ins with their bits, the four
/// built-in aggregates, an abstract `rep:testAbstract`, and `jcr:all`.
fn privileges() -> Node {
    let built_ins = [
        "rep:readNodes",
        "rep:readProperties",
        "rep:addProperties",
        "rep:alterProperties",
        "rep:removeProperties",
        "jcr:addChildNodes",
        "jcr:removeChildNodes",
        "jcr:removeNode",
        "jcr:readAccessControl",
        "jcr:modifyAccessControl",
        "jcr:nodeTypeManagement",
        "jcr:versionManagement",
        "jcr:lockManagement",
        "jcr:lifecycleManagement",
        "jcr:retentionManagement",
        "jcr:workspaceManagement",
        "jcr:nodeTypeDefinitionManagement",
        "jcr:namespaceManagement",
        "rep:privilegeManagement",
        "rep:userManagement",
        "rep:indexDefinitionManagement",
    ];
    let bits = |value: i64| value.to_string();
    let mut store =
        Node::typed("rep:Privileges").multiple("rep:next", PropertyType::Long, &[&bits(1 << 22)]);
    for (position, name) in built_ins.iter().enumerate() {
        store = store.child(
            name,
            Node::typed("rep:Privilege").multiple(
                "rep:bits",
                PropertyType::Long,
                &[&bits(1 << position)],
            ),
        );
    }
    let aggregates: [(&str, &[&str], i64); 4] = [
        ("jcr:read", &["rep:readNodes", "rep:readProperties"], 3),
        (
            "jcr:modifyProperties",
            &[
                "rep:addProperties",
                "rep:alterProperties",
                "rep:removeProperties",
            ],
            28,
        ),
        (
            "jcr:write",
            &[
                "jcr:modifyProperties",
                "jcr:addChildNodes",
                "jcr:removeChildNodes",
                "jcr:removeNode",
            ],
            252,
        ),
        ("rep:write", &["jcr:write", "jcr:nodeTypeManagement"], 1276),
    ];
    for (name, members, value) in aggregates {
        store = store.child(
            name,
            Node::typed("rep:Privilege")
                .names("rep:aggregates", members)
                .multiple("rep:bits", PropertyType::Long, &[&bits(value)]),
        );
    }
    let all_members: Vec<&str> = built_ins
        .iter()
        .copied()
        .filter(|name| !name.starts_with("rep:read") && !name.ends_with("Properties"))
        .chain(["jcr:read", "jcr:modifyProperties", "rep:testAbstract"])
        .collect();
    store
        .child(
            "rep:testAbstract",
            Node::typed("rep:Privilege")
                .boolean("rep:isAbstract", true)
                .multiple("rep:bits", PropertyType::Long, &[&bits(1 << 21)]),
        )
        .child(
            "jcr:all",
            Node::typed("rep:Privilege")
                .names("rep:aggregates", &all_members)
                .multiple("rep:bits", PropertyType::Long, &[&bits((1 << 22) - 1)]),
        )
}

/// A store with an empty type registry, the namespaces, the privileges,
/// an empty permission store for workspace `default`, `/content` with the
/// nodes the interop setup creates, and a system user.
pub(super) fn initial() -> (MemorySegments, RecordIdentifier) {
    initial_with_user(system_user())
}

/// [`initial`] with `user` as the system user.
pub(super) fn initial_with_user(user: Node) -> (MemorySegments, RecordIdentifier) {
    initial_with(
        Node::typed("rep:PermissionStore").child("default", Node::typed("rep:PermissionStore")),
        user,
    )
}

/// The system user [`initial`] holds, without a policy.
pub(super) fn system_user() -> Node {
    Node::typed("rep:SystemUser").string("rep:principalName", SERVICE)
}

/// [`initial`] without the permission root of workspace `default`.
pub(super) fn initial_without_workspace() -> (MemorySegments, RecordIdentifier) {
    initial_with(Node::typed("rep:PermissionStore"), system_user())
}

fn initial_with(permission_store: Node, user: Node) -> (MemorySegments, RecordIdentifier) {
    let mut namespaces = Node::typed("rep:Unstructured");
    for (prefix, uri) in MAPPINGS {
        namespaces = namespaces.string(prefix, uri);
    }
    let system = Node::typed("rep:system")
        .child("jcr:nodeTypes", Node::typed("rep:nodeTypes"))
        .child("rep:namespaces", namespaces)
        .child("rep:privileges", privileges())
        .child("rep:permissionStore", permission_store)
        .child("jcr:versionStorage", Node::typed("nt:unstructured"));
    let unstructured = || Node::typed("nt:unstructured");
    let content = unstructured()
        .child(
            "acl",
            unstructured().child("child", unstructured()).ordered(),
        )
        .child(
            "tree",
            unstructured()
                .child("a", unstructured().child("b", unstructured()).ordered())
                .child("other", unstructured())
                .ordered(),
        )
        .child("Aa", unstructured())
        .child("BB", unstructured())
        .ordered();
    let home = unstructured().child(
        "users",
        unstructured().child(
            "system",
            unstructured().child("sling", unstructured().child("service", user)),
        ),
    );
    let root = Node::typed("rep:root")
        .child("jcr:system", system)
        .child("content", content)
        .child("home", home)
        .ordered();
    let super_root = Node::default()
        .child("root", root)
        .child("checkpoints", Node::default());
    let mut writer = writer();
    let head = write(&mut writer, &super_root);
    (writer.finish().unwrap(), head)
}

/// Stages JSON `lines` over `head`.
pub(super) fn run(
    staged: &StagedSegments<'_>,
    head: RecordIdentifier,
    lines: &[&str],
) -> EditResult<StagedBatch> {
    let generation = crate::writer::content_edit::fixture::GENERATION;
    stage(
        staged,
        head,
        &operations(lines),
        crate::writer::content_edit::pipeline::NewBinaries::Segments,
        &SessionValues::default(),
        true,
        &mut || Ok(RecordWriter::new(staged.sink(), generation)),
    )
}

/// Stages `lines` and returns the new head.
pub(super) fn apply(
    staged: &StagedSegments<'_>,
    head: RecordIdentifier,
    lines: &[&str],
) -> RecordIdentifier {
    run(staged, head, lines)
        .unwrap()
        .head_after
        .expect("the batch changes the store")
}

/// The store with every type registered.
pub(super) fn bootstrap(staged: &StagedSegments<'_>, head: RecordIdentifier) -> RecordIdentifier {
    apply(
        staged,
        head,
        &[&cnd_line(BUILT_INS), &cnd_line(ACCESS_CONTROL_TYPES)],
    )
}

/// The rule and details of a refusal.
pub(super) fn refusal(result: EditResult<StagedBatch>) -> (&'static str, String) {
    match result {
        Err(EditError::Refused {
            problem: EditProblem::Refused { rule, details, .. },
            ..
        }) => (rule, details),
        Err(other) => panic!("expected a rule's refusal, got {other}"),
        Ok(_) => panic!("expected a refusal, the batch was accepted"),
    }
}

/// An `add-ace` line.
pub(super) fn add_ace(path: &str, principal: &str, allow: bool, privileges: &[&str]) -> String {
    entry_line("add-ace", path, principal, allow, privileges, "")
}

/// An `add-ace` line with a `restrictions` object's JSON.
pub(super) fn add_ace_restricted(
    path: &str,
    principal: &str,
    allow: bool,
    privileges: &[&str],
    restrictions: &str,
) -> String {
    entry_line("add-ace", path, principal, allow, privileges, restrictions)
}

/// A line of `op` with an inline entry; `path` `"null"` addresses the
/// repository.
pub(super) fn entry_line(
    op: &str,
    path: &str,
    principal: &str,
    allow: bool,
    privileges: &[&str],
    restrictions: &str,
) -> String {
    let path = if path == "null" {
        "null".to_owned()
    } else {
        format!("\"{path}\"")
    };
    let restrictions = if restrictions.is_empty() {
        String::new()
    } else {
        format!(",\"restrictions\":{restrictions}")
    };
    format!(
        r#"{{"op":"{op}","path":{path},{}{restrictions}}}"#,
        entry_fields(principal, allow, privileges)
    )
}

/// An entry's fields, without braces.
pub(super) fn entry_fields(principal: &str, allow: bool, privileges: &[&str]) -> String {
    let privileges: Vec<String> = privileges
        .iter()
        .map(|name| format!("\"{name}\""))
        .collect();
    format!(
        r#""principal":"{principal}","allow":{allow},"privileges":[{}]"#,
        privileges.join(",")
    )
}

/// The names of the children of the node at `at`, in enumeration order.
pub(super) fn children(
    staged: &StagedSegments<'_>,
    head: RecordIdentifier,
    at: &str,
) -> Vec<String> {
    node(staged, head, at).map_or_else(Vec::new, |state| {
        state
            .child_node_entries()
            .unwrap()
            .into_iter()
            .map(|(name, _)| name)
            .collect()
    })
}

/// Whether a node exists at `at`.
pub(super) fn exists(staged: &StagedSegments<'_>, head: RecordIdentifier, at: &str) -> bool {
    node(staged, head, at).is_some()
}

/// The hash node of `principal`'s entries for `path`.
pub(super) fn hash_node(principal: &str, path: &str) -> String {
    format!(
        "{STORE}/{principal}/{}",
        crate::hashing::utf16_string_hash(path)
    )
}
