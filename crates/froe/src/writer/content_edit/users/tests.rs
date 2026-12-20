//! End-to-end tests of user management (`write-user-management.md`): the
//! operations through the pipeline over an in-memory store with the user,
//! access-control and built-in types registered by a CND import, the
//! unique `uuid` and `principalName` indexes, and the interoperability
//! store's authorizables.

mod binaries;
mod calls;
mod creation;
mod duplicate_keys;
mod java_names;
mod membership;
mod validators;

use crate::content::property::PropertyType;
use crate::segment::record::RecordIdentifier;
use crate::writer::content_edit::fixture::{GENERATION, Node, operations, write, writer};
use crate::writer::content_edit::pipeline::{StagedBatch, StagedSegments, stage};
use crate::writer::content_edit::problem::{EditError, EditProblem, EditResult};
use crate::writer::content_edit::session::values::SessionValues;
use crate::writer::content_edit::system::content_root;
use crate::writer::content_edit::system::tests::{BUILT_INS, MAPPINGS, cnd_line, node, values};
use crate::writer::content_edit::tree::EditTree;
use crate::writer::memory_segments::MemorySegments;
use crate::writer::record_writer::RecordWriter;

use super::content_identifier;

/// The user, token, cache and access-control types, as
/// `builtin_nodetypes.cnd` declares them.
const USER_TYPES: &str = r"
<jcr='http://www.jcp.org/jcr/1.0'>
<nt='http://www.jcp.org/jcr/nt/1.0'>
<mix='http://www.jcp.org/jcr/mix/1.0'>
<rep='internal'>

[mix:referenceable] mixin
  - jcr:uuid (STRING) mandatory autocreated protected INITIALIZE

[rep:AccessControllable] mixin
  + rep:policy (rep:Policy) protected IGNORE
[rep:Policy] abstract
[rep:ACL] > rep:Policy orderable
  + * (rep:ACE) = rep:GrantACE protected IGNORE
[rep:ACE]
  - rep:principalName (STRING) protected mandatory IGNORE
  - rep:privileges (NAME) protected mandatory multiple IGNORE
  - * (UNDEFINED) protected IGNORE
  + rep:restrictions (rep:Restrictions) = rep:Restrictions protected IGNORE
[rep:GrantACE] > rep:ACE
[rep:DenyACE] > rep:ACE
[rep:Restrictions]
  - * (UNDEFINED) protected IGNORE
  - * (UNDEFINED) protected multiple IGNORE
[rep:Permissions]
  - * (UNDEFINED) protected IGNORE
  - * (UNDEFINED) protected multiple IGNORE
  + * (rep:Permissions) = rep:Permissions protected IGNORE

[rep:Authorizable] > mix:referenceable, nt:hierarchyNode abstract
  + * (nt:base) = nt:unstructured VERSION
  - rep:principalName (STRING) protected mandatory
  - rep:authorizableId (STRING) protected
  - * (UNDEFINED)
  - * (UNDEFINED) multiple
[rep:Impersonatable] mixin
  - rep:impersonators (STRING) protected multiple
[rep:User] > rep:Authorizable, rep:Impersonatable
  + rep:pwd (rep:Password) = rep:Password protected
  - rep:password (STRING) protected
  - rep:disabled (STRING) protected
[rep:SystemUser] > rep:User
[rep:Password]
  - * (UNDEFINED) protected
  - * (UNDEFINED) protected multiple
[rep:MemberReferences]
  - rep:members (WEAKREFERENCE) protected multiple
[rep:MemberReferencesList]
  + * (rep:MemberReferences) = rep:MemberReferences protected COPY
[rep:Group] > rep:Authorizable, rep:MemberReferences
  + rep:membersList (rep:MemberReferencesList) = rep:MemberReferencesList protected COPY
[rep:AuthorizableFolder] > nt:hierarchyNode
  + * (rep:Authorizable) = rep:User VERSION
  + * (rep:AuthorizableFolder) = rep:AuthorizableFolder VERSION
[rep:Cache] > rep:Unstructured
  - rep:expiration (LONG) protected IGNORE
[rep:Token] > mix:referenceable
  - rep:token.key (STRING) protected mandatory
  - rep:token.exp (DATE) protected mandatory
  - * (UNDEFINED) protected
  - * (UNDEFINED) multiple protected
";

/// The built-in types with `mix:created` on `nt:hierarchyNode`, as Oak's.
fn built_ins() -> String {
    BUILT_INS.replace(
        "[nt:hierarchyNode] abstract",
        "[mix:created] mixin\n  - jcr:created (DATE) autocreated protected\n  \
         - jcr:createdBy (STRING) autocreated protected\n\n\
         [nt:hierarchyNode] > mix:created abstract",
    )
}

/// The ID, principal and node of the interoperability store's user.
pub(super) const SLINGSHOT: &str = "slingshot1";
pub(super) const SLINGSHOT_PATH: &str = "/home/users/s/slingshot1";
/// The interoperability store's group.
pub(super) const INTEROP_GROUP: &str = "interop-group";
pub(super) const INTEROP_GROUP_PATH: &str = "/home/groups/i/interop-group";
pub(super) const ADMIN_PATH: &str = "/home/users/a/admin";
pub(super) const SERVICE_PATH: &str = "/home/users/system/froe/froe-service";

/// The privilege store: `jcr:read` over two built-ins, and `jcr:all`.
fn privileges() -> Node {
    let long = |value: i64| value.to_string();
    Node::typed("rep:Privileges")
        .multiple("rep:next", PropertyType::Long, &[&long(1 << 21)])
        .child(
            "rep:readNodes",
            Node::typed("rep:Privilege").multiple("rep:bits", PropertyType::Long, &["1"]),
        )
        .child(
            "rep:readProperties",
            Node::typed("rep:Privilege").multiple("rep:bits", PropertyType::Long, &["2"]),
        )
        .child(
            "jcr:read",
            Node::typed("rep:Privilege")
                .names("rep:aggregates", &["rep:readNodes", "rep:readProperties"])
                .multiple("rep:bits", PropertyType::Long, &["3"]),
        )
        .child(
            "jcr:all",
            Node::typed("rep:Privilege")
                .names("rep:aggregates", &["jcr:read"])
                .multiple("rep:bits", PropertyType::Long, &[&long((1 << 21) - 1)]),
        )
}

/// A committed authorizable of `primary` type named after its ID.
pub(super) fn authorizable(primary: &str, id: &str, principal: &str) -> Node {
    Node::typed(primary)
        .string("rep:authorizableId", id)
        .string("jcr:uuid", &content_identifier(id))
        .string("rep:principalName", principal)
        .prop(
            "jcr:created",
            PropertyType::Date,
            "2026-01-01T00:00:00.000Z",
        )
        .string("jcr:createdBy", "admin")
}

/// A unique property index over `property`, its entries by value.
fn unique_index(property: &str, entries: &[(&str, &str)]) -> Node {
    let mut storage = Node::default();
    for (value, path) in entries {
        storage = storage.child(
            &crate::index::property::key_encoding::encode_key(value),
            Node::default().multiple("entry", PropertyType::String, &[path]),
        );
    }
    Node::typed("oak:QueryIndexDefinition")
        .string("type", "property")
        .names("propertyNames", &[property])
        .boolean("unique", true)
        .prop("reindex", PropertyType::Boolean, "false")
        .child(":index", storage)
}

/// The store: namespaces, privileges, a permission store, the indexes,
/// `admin`, `anonymous`, `slingshot1`, a system user and `interop-group`.
pub(super) fn initial() -> (MemorySegments, RecordIdentifier) {
    let mut namespaces = Node::typed("rep:Unstructured");
    for (prefix, uri) in MAPPINGS {
        namespaces = namespaces.string(prefix, uri);
    }
    let system = Node::typed("rep:system")
        .child("jcr:nodeTypes", Node::typed("rep:nodeTypes"))
        .child("rep:namespaces", namespaces)
        .child("rep:privileges", privileges())
        .child(
            "rep:permissionStore",
            Node::typed("rep:PermissionStore").child("default", Node::typed("rep:PermissionStore")),
        )
        .child("jcr:versionStorage", Node::typed("nt:unstructured"));
    let folder = || Node::typed("rep:AuthorizableFolder");
    let users = folder()
        .child(
            "a",
            folder()
                .child("admin", authorizable("rep:User", "admin", "admin"))
                .child(
                    "anonymous",
                    authorizable("rep:User", "anonymous", "anonymous"),
                ),
        )
        .child(
            "s",
            folder().child(
                SLINGSHOT,
                authorizable("rep:User", SLINGSHOT, SLINGSHOT).string(
                    "rep:password",
                    "{SHA-256}f9b9efb34cf72c90-1000-\
                     8d69f62925e0422a0d54308d09ce6916a94717b186e0540390affe94c9a3455c",
                ),
            ),
        )
        .child(
            "system",
            folder().child(
                "froe",
                folder().child(
                    "froe-service",
                    authorizable("rep:SystemUser", "froe-service", "froe-service"),
                ),
            ),
        );
    let groups = folder().child(
        "i",
        folder().child(
            INTEROP_GROUP,
            authorizable("rep:Group", INTEROP_GROUP, INTEROP_GROUP),
        ),
    );
    let home = folder().child("users", users).child("groups", groups);
    let committed = [
        ("admin", ADMIN_PATH),
        ("anonymous", "/home/users/a/anonymous"),
        (SLINGSHOT, SLINGSHOT_PATH),
        ("froe-service", SERVICE_PATH),
        (INTEROP_GROUP, INTEROP_GROUP_PATH),
    ];
    let identifiers: Vec<(String, &str)> = committed
        .iter()
        .map(|(id, path)| (content_identifier(id), *path))
        .collect();
    let uuid_entries: Vec<(&str, &str)> = identifiers
        .iter()
        .map(|(uuid, path)| (uuid.as_str(), *path))
        .collect();
    let index = Node::typed("nt:unstructured")
        .child("uuid", unique_index("jcr:uuid", &uuid_entries))
        .child(
            "principalName",
            unique_index("rep:principalName", &committed)
                .names("declaringNodeTypes", &["rep:Authorizable"]),
        );
    let root = Node::typed("rep:root")
        .child("jcr:system", system)
        .child("oak:index", index)
        .child("content", Node::typed("nt:unstructured"))
        .child("home", home)
        .ordered();
    let super_root = Node::default()
        .child("root", root)
        .child("checkpoints", Node::default());
    let mut writer = writer();
    let head = write(&mut writer, &super_root);
    (writer.finish().unwrap(), head)
}

/// The head with `node` put at `parent/name`, unvalidated.
pub(super) fn grafted(
    staged: &StagedSegments<'_>,
    head: RecordIdentifier,
    parent: &str,
    name: &str,
    node: &Node,
) -> RecordIdentifier {
    let before = content_root(staged, head).unwrap();
    let mut writer = RecordWriter::new(staged.sink(), GENERATION);
    let record = write(&mut writer, node);
    writer.finish().unwrap();
    let mut tree = EditTree::over_root(staged, head, before.record_identifier()).unwrap();
    let segments: Vec<&str> = parent
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect();
    tree.graft(&segments, name, record).unwrap();
    let mut writer = RecordWriter::new(staged.sink(), GENERATION);
    let written = tree.write(&mut writer).unwrap().unwrap();
    writer.finish().unwrap();
    written.head
}

/// Stages JSON `lines` over `head`.
pub(super) fn run(
    staged: &StagedSegments<'_>,
    head: RecordIdentifier,
    lines: &[&str],
) -> EditResult<StagedBatch> {
    let generation = GENERATION;
    stage(
        staged,
        head,
        &operations(lines),
        crate::writer::content_edit::pipeline::NewBinaries::Segments,
        &SessionValues::default(),
        false,
        &mut || Ok(RecordWriter::new(staged.sink(), generation)),
    )
}

/// Stages `lines`; the batch and its new head.
pub(super) fn apply(
    staged: &StagedSegments<'_>,
    head: RecordIdentifier,
    lines: &[&str],
) -> (StagedBatch, RecordIdentifier) {
    let batch = run(staged, head, lines).unwrap();
    let head = batch.head_after.unwrap_or(head);
    (batch, head)
}

/// The store with every type registered.
pub(super) fn bootstrap(staged: &StagedSegments<'_>, head: RecordIdentifier) -> RecordIdentifier {
    apply(
        staged,
        head,
        &[&cnd_line(&built_ins()), &cnd_line(USER_TYPES)],
    )
    .1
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

/// Whether a node exists at `at`.
pub(super) fn exists(staged: &StagedSegments<'_>, head: RecordIdentifier, at: &str) -> bool {
    node(staged, head, at).is_some()
}

/// The text values of `name` at `at`.
pub(super) fn texts(
    staged: &StagedSegments<'_>,
    head: RecordIdentifier,
    at: &str,
    name: &str,
) -> Vec<String> {
    values(staged, head, at, name)
}

/// The visible child names at `at`, in stored order.
pub(super) fn children(
    staged: &StagedSegments<'_>,
    head: RecordIdentifier,
    at: &str,
) -> Vec<String> {
    node(staged, head, at)
        .unwrap()
        .child_node_entries()
        .unwrap()
        .into_iter()
        .map(|(name, _)| name)
        .filter(|name| !name.starts_with(':'))
        .collect()
}

/// The event lines of a batch: `kind id path detail`.
pub(super) fn events(batch: &StagedBatch) -> Vec<String> {
    batch
        .users
        .iter()
        .map(|event| {
            format!(
                "{} {} {}{}",
                event.kind.name(),
                event.id,
                event.path,
                event
                    .detail
                    .as_ref()
                    .map(|detail| format!(" {detail}"))
                    .unwrap_or_default()
            )
        })
        .collect()
}
