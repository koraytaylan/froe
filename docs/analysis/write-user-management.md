# User management: what Oak's user manager writes and validates, and what froe does about it

Behaviour-exact specification of user and group content under the pinned
Sling image, written so that froe can lift the blanket **R-authorizable** and
**R-external-identity** refusals of
[`write-content-edits.md`](write-content-edits.md) (cited as **CE §n**) and
add dedicated operations that reproduce Oak's `UserManager`, `User`, `Group`,
`Impersonation` and `Authorizable` API calls exactly, for an administrative
session — froe runs offline with file-system authority, so every permission
check passes as it does for `admin`.

It answers four questions for every case:

* what Oak's API call writes, byte for byte where bytes are determined, and
  which values are random (and with what distribution);
* what the commit-hook chain (CE §1.6) checks and refuses, with codes;
* what the JCR session layer refuses before a commit is even attempted —
  this matters because froe's generic operations are specified as session
  calls (CE §2);
* which synchronous indexes change.

Dispositions follow CE: **reproduce**, **leave to the lane**, **refuse by
name**. A refusal here is always a case Oak refuses too, unless it is marked
**policy** and listed in §11.

## Sources and revisions

Oak Java is cited as `<module>` and a path below
`src/main/java/org/apache/jackrabbit/oak/`; `oak-core` `security/user/X.java`
is `oak-core/src/main/java/org/apache/jackrabbit/oak/security/user/X.java`.
Node types are cited as **CND** for `oak-core`
`src/main/resources/org/apache/jackrabbit/oak/builtin_nodetypes.cnd`. The
revision read is the pinned commit `4984c4cf26` (see
[`README.md`](README.md)).

The consumer build is Oak **1.90.0** (tag `jackrabbit-oak-1.90.0`). Every
file cited below was diffed against the tag. Only three differ, all in the
same way, and **1.90.0 is what is specified**:

| File | Trunk (pinned) | 1.90.0 (specified) |
| --- | --- | --- |
| `oak-core` `security/user/UserManagerImpl.java` | adds `createUserWithAbsolutePath` / `createGroupWithAbsolutePath`; `createUser`/`createGroup` refactored into `buildUser`/`buildGroup` with identical effect | no absolute-path variants; the bodies quoted in §2 inline |
| `oak-core` `security/user/UserProvider.java` | adds `createUserAtAbsolutePath` / `createGroupAtAbsolutePath` | absent |
| `oak-jcr` `jcr/delegate/UserManagerDelegator.java` | delegates the two new methods | absent |

froe therefore offers no "create at absolute path" operation: the 1.90.0 API
has none.

Identical between the tag and the pinned commit (checked with
`git diff --stat jackrabbit-oak-1.90.0 HEAD`): `security/user/` —
`UserConfigurationImpl`, `AuthorizableBaseProvider`, `Utils`,
`AuthorizableImpl`, `UserImpl`, `SystemUserImpl`, `GroupImpl`,
`MembershipProvider`, `MembershipWriter`, `ImpersonationImpl`,
`AuthorizablePropertiesImpl`, `UserValidator`, `UserValidatorProvider`,
`CacheValidatorProvider`, `RandomAuthorizableNodeName`, `PasswordHistory`,
`UserInitializer`, `EveryoneMembershipProvider`, `whiteboard/*`; all of
`oak-security-spi` `spi/security/user/` (incl. `util/PasswordUtil`,
`util/UserUtil`, `action/*`) and `plugins/tree/TreeUtil`; `oak-core`
`security/internal/*`, `security/authorization/accesscontrol/*`,
`security/authentication/token/TokenValidatorProvider`,
`core/MutableTree`, `plugins/tree/impl/AbstractMutableTree`,
`plugins/identifier/IdentifierManager`,
`plugins/index/reference/ReferenceEditor`; `oak-auth-external`
`.../external/impl/principal/*`; `oak-authorization-principalbased`; `oak-jcr`
`jcr/session/*`; `oak-commons` `commons/UUIDUtils`,
`commons/collections/{CollectionUtils,MapUtils}`; `oak-store-spi`
`plugins/memory/PropertyBuilder`; CND.

Two classes live outside Oak, in `jackrabbit-jcr-commons` **2.22.3** as
shipped in the image
(`artifacts/org/apache/jackrabbit/jackrabbit-jcr-commons/2.22.3/`); they were
read from the jar's bytecode (`javap -c`): `util/Text.escapeIllegalJcrChars`
/ `unescapeIllegalJcrChars` and `util/ISO8601.format`.

The Sling side (image `docker.io/apache/sling@sha256:8722cd66…`, feature
`org.apache.sling.starter-14-oak_tar.slingosgifeature`, cited as
**FEATURE**) and the `OSGI-INF/*.xml` descriptors of the image's 1.90.0 jars
(cited as **DS** with the component name) were read from the extracted image.

**Empirical evidence** (cited as **STORE**): the interoperability start store
(`interop/content-edit/start`, produced by the pinned image, which created
`interop-member-one`, `interop-member-two` and `interop-group` through Sling's
user-manager servlet, `crates/froe-cli/tests/interop/sling.rs`
`populate_group_with_members`), read with `froe get`. Every structural claim
in §2 was checked against it; the password hash of `slingshot1`
(`{SHA-256}f9b9efb34cf72c90-1000-8d69f629…455c`) was recomputed from the
algorithm of §2.6 and matches; every `jcr:uuid` in `/home` equals §2.4's
derivation.

Builds on (does not repeat): CE (the chain, the edit shapes, the property
family, `TypeEditor`, `:childOrder`, move and copy),
[`index-property-storage.md`](index-property-storage.md) (**IPS**),
[`write-commit-path.md`](write-commit-path.md).

---

## 1. The user configuration in effect

### 1.1 Parameters

`UserConfigurationImpl` (DS `org.apache.jackrabbit.oak.security.user.UserConfigurationImpl`)
is activated with its descriptor defaults overlaid by FEATURE's configuration
of the same PID (`activate` → `setParameters(ConfigurationParameters.of(properties))`).
`SecurityProviderRegistration.createSecurityProvider` (`oak-core`
`security/internal/SecurityProviderRegistration.java`) then merges three
whiteboard-backed parameters into it (`ConfigurationInitializer.initializeConfiguration`:
`ConfigurationParameters.of(base.getParameters(), parameters)`).

| Parameter | Value in effect | Source |
| --- | --- | --- |
| `usersPath` | `/home/users` | FEATURE (DS default `/rep:security/rep:authorizables/rep:users`) |
| `groupsPath` | `/home/groups` | FEATURE |
| `systemRelativePath` | `system` | DS default |
| `defaultDepth` | **1** (FEATURE gives the string `"1"`; `ConfigurationParameters.convertToNumber` → `Integer.valueOf`) | FEATURE; STORE: every authorizable sits one folder below the root |
| `importBehavior` | `besteffort` | FEATURE (DS default `ignore`) — changes `Group.addMembers` (§3.2) |
| `passwordHashAlgorithm` | `SHA-256` | DS default |
| `passwordHashIterations` | `1000` | DS default |
| `passwordSaltSize` | `8` (bytes) | DS default |
| `passwordMaxAge`, `initialPasswordChange`, `passwordHistorySize` | `0`, `false`, `0` | DS defaults — so **no `rep:pwd` node and no password history is ever written** (§2.6) |
| `cacheExpiration` | `0` | DS default — principal cache disabled, `rep:cache` is never written by Oak itself |
| `supportAutoSave` | `false` | DS default |
| `allowDisableAnonymous` | `true` | DS default |
| `enableRFC7613UsercaseMappedProfile` | `false` | DS default — no NFKC step in §2.4 |
| `adminId`, `anonymousId` | `admin`, `anonymous` | not configured; `UserUtil.getAdminId` / `getAnonymousId` defaults |
| `impersonatorPrincipals` | empty | not configured |
| `authorizableNodeName` | whiteboard over `AuthorizableNodeName` services → **`RandomAuthorizableNodeName`, length 21** | §1.2 |
| `authorizableActionProvider` | whiteboard over `AuthorizableActionProvider` services → `DefaultAuthorizableActionProvider` with `AccessControlAction` | §1.3 |
| membership split size | **100** values per `rep:members` property | `MembershipWriter.DEFAULT_MEMBERSHIP_THRESHOLD`; the setter is test-only |

### 1.2 Node names are random

`RandomAuthorizableNodeName` (DS: `configuration-policy="require"`) is
activated because FEATURE configures its PID (`length:Integer = 21`). The
whiteboard `WhiteboardAuthorizableNodeName.generateNodeName` uses the first
registered service and falls back to `AuthorizableNodeName.DEFAULT` only when
none is registered; no other bundle in the image provides the service. Hence:

> **Node name of every new authorizable** = 21 characters, each drawn
> independently and uniformly (`SecureRandom.nextInt(64)`) from
> `a–z A–Z 0–9 - _` (in that index order). The authorizable ID never appears
> in the path. (STORE: `IjabNJcHMCvmzYrkqNtmE`, `x-z0z9JsyXsaPJ09GTMGs`,
> `B2-XUq_BhbUIvYL4nhF9f`.)

### 1.3 Authorizable actions

`DefaultAuthorizableActionProvider` is configured by FEATURE with
`enabledActions = [AccessControlAction]`, `userPrivilegeNames = [jcr:all]`,
`groupPrivilegeNames = [jcr:read]`. `ExternalAuthorizableActionProvider`
(DS, `configuration-policy="require"`) has no configuration and is inactive.
`AccessControlAction` (`oak-security-spi` `spi/security/user/action/AccessControlAction.java`)
acts **only** in `onCreate(User, password, …)` and `onCreate(Group, …)`; its
`onCreate(systemUser…)` is the interface default (no-op), and `onRemove`,
`onPasswordChange` are `AbstractAuthorizableAction` no-ops. It is not a
`UserAction` or `GroupAction`, so disable, impersonation and membership
changes run no action. `administrativePrincipals` (authorization parameter) is
not configured, so no principal is exempt.

### 1.4 What else is in the chain for this content

From CE §1.5–1.6, the hooks and validators that act on user content:
`UserValidator` and `CacheValidator` (`UserConfigurationImpl.getValidators`),
`TokenValidator`, `ExternalIdentityValidator` (`ExternalPrincipalConfiguration`
is active; `DynamicGroupValidatorProvider` and `ExternalUserValidatorProvider`
are not), `AccessControlValidator` and `PermissionHook` (for the ACL that
`AccessControlAction` writes), `PrincipalPolicyValidator` (for system users'
principal policies), `TypeEditor`, `NameValidator`, and the synchronous index
editors. `RepMembersConflictHandler` and `CacheConflictHandler` are conflict
handlers and inert for froe's single-writer commit (CE §3.3).
`UserImporter` (XML import) is out of scope.

### 1.5 Sling repoinit

FEATURE's `repoinit` creates, at startup, service users
`create service user X with path system/sling` (→ `createSystemUser(X, "system/sling")`,
folder `/home/users/system/sling`), the users `slingshot1`/`slingshot2`, and
principal-based ACLs for the service users. Principal-based authorization
applies to system users below
`/home/users/system/sling` (FEATURE `FilterProviderImpl.path`). None of this
runs at commit time; it only explains the content froe will find.

---

## 2. Creating users, system users and groups

### 2.1 The API calls

`UserManagerImpl` 1.90.0:

| Call | Equivalent full call |
| --- | --- |
| `createUser(id, pw)` | `createUser(id, pw, new PrincipalImpl(id), null)` |
| `createUser(id, pw, principal, intermediatePath)` | — |
| `createSystemUser(id, intermediatePath)` | principal `new PrincipalImpl(id)`; no password; `SystemUserImpl` |
| `createGroup(id)` | `createGroup(id, new PrincipalImpl(id), null)` |
| `createGroup(principal)` / `createGroup(principal, path)` | `createGroup(principal.getName(), principal, path)` |
| `createGroup(id, principal, intermediatePath)` | — |

### 2.2 Order of operations

`createUser(id, pw, principal, intermediatePath)`:

1. `checkValidId(id)` — empty → `IllegalArgumentException("Invalid ID")`;
   `getAuthorizable(id) != null` → `AuthorizableExistsException`.
2. `checkValidPrincipal(principal, false)` — null/empty name →
   `IllegalArgumentException`; name `everyone` for a user →
   `IllegalArgumentException`; `getAuthorizable(principal) != null` (a query
   `SELECT * FROM [rep:Authorizable] WHERE [rep:principalName] = $name`,
   `UserProvider.getAuthorizableByPrincipal`) → `AuthorizableExistsException`.
3. `intermediatePath = namePathMapper.getOakPath(intermediatePath)` if non-null.
4. `userProvider.createUser(id, intermediatePath)` → §2.3.
5. `setPrincipal`: `rep:principalName` = principal name (STRING).
6. if `pw != null`: `setPassword(tree, id, pw, false)` → §2.6.
7. `onCreate(user, pw)` → `AccessControlAction` → §2.7.

`createSystemUser(id, intermediatePath)`: steps 1–2 with
`new PrincipalImpl(id)`; **no step 3** (the path is passed unmapped);
`userProvider.createSystemUser` (§2.3); step 5; `onCreate(systemUser)` — no
action acts (§1.3).

`createGroup(id, principal, intermediatePath)`: steps 1–2 with `isGroup =
true` (`everyone` allowed), 3, `userProvider.createGroup`, 5, `onCreate(group)`
→ §2.7.

**Lookups see committed state only.** `getAuthorizable(id)` resolves the
content ID (§2.4) through `IdentifierManager.getTree` →
`SELECT * FROM [nt:base] WHERE [jcr:uuid] = $id OPTION(INDEX NAME [uuid] …)`,
and `getAuthorizable(principal)` through the `principalName` index. Index
content changes only in the commit hook, so neither lookup sees authorizables
created earlier in the same unsaved session. Consequences (§6.3): a duplicate
ID or principal created twice in one batch passes both checks and then fails
the commit on the unique indexes (`OakConstraint0030`); an ID whose
authorizable was removed earlier in the batch resolves to a tree that no
longer exists, `UserUtil.isType` answers false, and creation proceeds.

### 2.3 Where the node goes

`UserProvider.createAuthorizableNode(id, ntName, intermediatePath)`
(1.90.0):

1. `nodeName = generateNodeName(id)` — 21 random characters (§1.2).
2. `folder = createFolderNodes(nodeName, isGroup, intermediatePath)`:
   * `authRoot` = `/home/groups` for `rep:Group`, else `/home/users` (system
     users included).
   * `getFolderPath(nodeName, intermediatePath, authRoot)`:
     * if `intermediatePath` is null, empty or equal to `authRoot`: the
       **default structure** — `hint = Text.unescapeIllegalJcrChars(nodeName)`;
       for `i` in `0 .. defaultDepth` (once, depth 1): `segment` grows by
       `hint.charAt(i)` (or the last char if the hint is shorter) and the path
       gains `/` + `Text.escapeIllegalJcrChars(segment)`. For a random name
       both functions are the identity (the alphabet contains none of
       `%/:[]*|\t\r\n`, no `.`-only or space-bounded segment of length < 3),
       so **the folder is the name's first character**: `/home/users/I/IjabNJ…`.
     * otherwise, an absolute path must `startsWith(authRoot)` (a **string**
       prefix test) and is cut to `intermediatePath.substring(authRoot.length()+1)`;
       otherwise `ConstraintViolationException("Attempt to create authorizable at … outside of the configured root …")`.
       The path becomes `/` + the (relative) intermediate path, **with no
       default-depth folders appended**.
   * Walk from `authRoot + folderPath` up to the deepest existing ancestor
     (the root always exists); create every missing element below it with
     `Utils.getOrAddTree(…, rep:AuthorizableFolder)` — that is
     `TreeUtil.getOrAddChild` → `TreeUtil.addChild(tree, name, type)`:
     `addChild` + `jcr:primaryType` only, **no autocreated properties, no
     `:childOrder`** (STORE: folders carry no `jcr:created`). Elements `.` and
     `..` are interpreted by `getOrAddTree`.
   * **Collision descent:** while `folder` has a child named `nodeName` whose
     primary type is `rep:AuthorizableFolder`, descend into it.
3. **Name collision:** if `folder` has a child `nodeName`, use `nodeName + i`
   for the smallest `i ≥ 1` with no such child.
4. `TreeUtil.addChild(folder, nodeName, ntName, typeRoot, userId)` (5-argument
   form, `oak-security-spi` `plugins/tree/TreeUtil.java`): `jcr:primaryType`
   (NAME); no `:childOrder` (`rep:User`, `rep:SystemUser`, `rep:Group` are not
   orderable, CND); then `autoCreateItems`: **`jcr:uuid`** = random
   `UUID.randomUUID()` (overwritten in step 6), **`jcr:created`** (DATE) =
   `ISO8601.format(Calendar.getInstance())`, **`jcr:createdBy`** (STRING) =
   `Objects.toString(contentSession.getAuthInfo().getUserID(), "")`. (Inherited
   through `rep:Authorizable > mix:referenceable, nt:hierarchyNode` and
   `nt:hierarchyNode > mix:created`, CND.) No child node is autocreated
   (`rep:pwd` is not autocreated).
5. `rep:authorizableId` (STRING) = `id`, verbatim.
6. `jcr:uuid` (STRING) = content ID (§2.4).

> **Correction (plan 0012).** `UserManagerImpl.createUser` and
> `createGroup` first map `intermediatePath` with the session's
> `NamePathMapper.getOakPath` (`createSystemUser` does not): a path that
> does not parse maps to `null` — the default structure; an expanded name
> maps to its prefix; an identifier path `[…]` resolves through
> `IdentifierManager.getPath` (a non-UUID identifier is
> `IllegalArgumentException`, one that resolves to nothing is `null`).
> `root.getTree(folderPath)` walks `PathUtils.elements`: a trailing `/`
> adds nothing, an empty element fails `getChildNode`'s `checkValidName`
> (`IllegalArgumentException: Invalid name: `). A `..` that climbs above
> the root fails `getParent` (`IllegalStateException: root tree does not
> have a parent`). froe reproduces all of these.
>
> An absolute path cut inside a supplementary character
> (`substring(authRoot.length() + 1)` keeps the low surrogate) is
> reproduced too (it was refused as **R-um-path** until then). The session
> holds the folder under the Java string; the segment writer stores the
> key as `getBytes(UTF_8)` encodes it — `?` for the lone surrogate — but
> hashes the map entry from the Java string. Every commit hook reads the
> written state (`Commit.apply` hands them the `SegmentNodeState` the
> writer produced), so they see `?…` and look it up by that name. Observed
> in the pinned image (Oak 1.90.0, `createUser`/`createGroup` with
> `"/home/users😀abc"`):
>
> - the folder as the root's **only** child: the template stores the name
>   and compares it, so the commit succeeds with `/home/groups/?abc/…`;
> - one child **among several**: `VersionEditor.childNodeAdded` enters
>   `node.child("?abc")`, which the stored hash misses, and mirrors the
>   folder's subtree as empty nodes; `TypeEditor` types the first new one
>   `rep:User` (the folder's default child type) and refuses it:
>   `OakConstraint0021: /home/users/?abc[[rep:User]]: Mandatory properties
>   '[jcr:uuid, jcr:primaryType, rep:principalName]' not found in a new
>   node of type '[rep:User]'`; a committed `?abc` folder is entered
>   instead, and the refusal names the mirrored authorizable below it;
> - a root flush (more than 10000 builder updates) rebases the session on
>   the written state: the folder is then found only by `?abc` (single
>   child) or not at all (several), and the object `createUser` returned
>   throws `IllegalStateException: Authorizable u1: underlying tree has
>   been disconnected.`; the commit ends as above.
>
> froe carries such a name as a *Java-only name* (`crate::java_name`),
> hashed and ordered by its UTF-16 units and written by its stored form,
> and settles it at the save as the hooks would
> (`EditTree::settle_java_names`). `VersionManager`'s history path
> (`a?/?b/…` for a `jcr:uuid` splitting a character) uses the same names;
> such a commit fails on `TypeEditor`'s `OakConstraint0012` as Oak's does.
>
> **Root flushes.** `SessionDelegate`'s root is a `MutableRoot`;
> `getRootState()` — called by `getQueryEngine()` whenever `modCount > 0`
> and by `updated()` past 10000 updates — writes the builder through the
> segment writer and rebases the session on the result
> (`SegmentNodeBuilder.getNodeState`). The writer emulation that follows
> (`tree::oak_map`, `writeNode` → `writeChildNodes` → `writeMap` →
> `writeMapBucket`, oak-segment-tar 1.90.0) decides where each entry
> stands after every flush and at the commit:
>
> - `writeChildNodes` writes against the base map only when both the base
>   and the new node have more than one child; otherwise one child goes
>   into the template (stored and compared by its stored name) and several
>   into a fresh map of `getChildNodeEntries()`;
> - `writeMap` unwraps a diff base, and makes a single change of a key the
>   base holds a diff record;
> - `writeMapBucket` rebuilds a leaf through a `HashMap` keyed by the
>   *decoded* names — every old entry is rehashed from its stored key, the
>   changes (Java strings) put last; a branch is written bucket by bucket,
>   stays a branch above 32 entries, and otherwise merges its buckets into
>   one leaf (rehashed by `MapEntry.compareTo`, which orders two entries of
>   one name and hash by their values' record identifiers; froe writes
>   those records, drawing its segments after the stored values' and in
>   write order, so a stored value comes first — one of Oak's draws, the
>   one the image showed in every run of TIE1–TIE6 — and `getEntry`'s
>   interpolation search finds the entry its probe lands on).
>   A later commit over such a map keeps both entries where it writes a
>   diff record (one changed child) or leaves a bucket as it is, and keeps
>   one entry per decoded key where it rebuilds a leaf — the later stored
>   one unless the key changed (observed with JspRun D1–D9; froe's
>   `writer::oak_map_update`, tests in `users/tests/duplicate_keys.rs`).
>   A diff record names the key record of the entry its key finds, and
>   `getEntries` replaces only that entry: its namesake stays (TIEH, the
>   state after `VersionHook`; S1–S3 saved). Within one batch the commit
>   writes the root's map over the one the last flush wrote, so a single
>   change after a flush that merged a leaf is a diff over that leaf,
>   which froe writes record for record from its replay (S1); a later
>   rebuild unwraps the diff and puts its entry last, over its namesake
>   (S4). `TypeEditor` judges each node against the parent the diff walk
>   descended from — the namesake its own entry holds, not the one a
>   lookup by path finds. `getChildNodeCount` counts both entries, less
>   one per removed name: a count above one keeps a map even of one
>   entry (E6, E7), and a count of one over names the batch all removed
>   leaves `Template` no first name — `NoSuchElementException` fails the
>   commit (E5). Full compaction (`FileStore.compactFull`) adds each
>   entry `getChildNodeEntries` yields to a fresh builder by name, so the
>   later of two entries of one key is kept and the other dropped with
>   its subtree (compaction S0, S1: froe's compaction digests equal to
>   Oak's).
>   The probe's division by `qH - pH` never meets zero, whatever the
>   leaf: the bounds keep `pH <= h <= qH`, and the probe after either
>   bound reaches `h` ends the search before the other can.
>
> Which calls flush, read in Oak 1.90.0 and observed in the image with
> `JspRun` (plain Oak, Sling's `importBehavior` `besteffort`): every
> `createUser`/`createGroup`/`createSystemUser` (`checkValidId`'s
> `getAuthorizable`, `checkValidPrincipal`'s principal query); any lookup
> by ID of an authorizable not created in the batch; a principal lookup
> (`grantImpersonation`, the `add-ace`/`set-acl` principal, the entries of
> an existing ACL read back, a principal-based policy). Member resolution
> under best effort makes none; neither do the other calls. Observed
> outcomes (each pinned by a test in `users::tests::java_names`):
>
> - after a flush the cut folder's entry stands under the Java string's
>   hash with the stored key `?abc`, found by neither; the object
>   `createUser` returned throws `IllegalStateException: Authorizable <id>:
>   underlying tree has been disconnected.` on its next call (H1, H6);
> - a later write that rebuilds the leaf hashes the entry from `?abc`, so
>   the commit finds it: a cut creation followed by any creation saves
>   (S6, S7, S7map);
> - a second creation under the same cut makes a second folder under the
>   Java string; the commit's `VersionEditor` enters the first through
>   `child("?abc")` and mirrors the second's subtree as empty nodes:
>   `OakConstraint0001: /home/users/?abc/u2[[]]: The primary type null does
>   not exist` (S1, S8, S8map, R4);
> - the second folder emptied before the save mirrors nothing; over a
>   template root the save keeps two `?abc` entries (S9tpl), over a map
>   root `MapRecord.compare` (which rehashes each stored key) reports the
>   old entries deleted and re-added, and `UserValidator` refuses the
>   administrator's "removal" with `OakConstraint0027` (S9map);
> - a flush inside `setProperty("x/y/p")` on a user below the cut, by
>   which of its five counted writes passes 10000: at `x`
>   `AccessDeniedException` (`TreeUtil.addChild`'s existence check), at
>   `x`'s type `IllegalStateException: The tree for …/x does not exist`,
>   at `y` `AccessDeniedException`, at `y`'s type `RepositoryException:
>   Node at …/x/y has no primary type.`, at `p` or not at all the commit's
>   `OakConstraint0021` (P1–P6).

`jcr:created` uses the JVM's default time zone; the image renders
`2026-12-08T21:38:21.535Z` (STORE), i.e. UTC, millisecond precision,
`Z` suffix (`ISO8601.format`: `YYYY-MM-DDThh:mm:ss.SSS` then `Z` for a zero
offset, else `±hh:mm`). `jcr:createdBy` is `admin` for the probe's session.

`createSystemUser` computes the relative path before step 1
(`UserProvider.createSystemUser`): `relSysPath = "system"`; if
`intermediatePath` is null, `relPath = "system"`; otherwise the path must
`startsWith("system")` or `startsWith("/home/users/system")` (string prefix
tests) or `ConstraintViolationException("System users must be located in the
'system' subtree of the user root.")`. The node is then created as a user
with intermediate path `relPath` — **directly in `/home/users/system` when no
path is given**, with no default-depth folder (STORE's service users are in
`/home/users/system/sling` because repoinit passed `system/sling`). A prefix
such as `systematic/x` passes this check and is refused at commit by
`UserValidator` code 28 (§5.1), because the hierarchy check is segment-wise.

### 2.4 `jcr:uuid`: the content ID

`AuthorizableBaseProvider.getContentID(String id)`:

```
s    = id.toLowerCase()                // Java String.toLowerCase(), default locale
uuid = UUID.nameUUIDFromBytes(s.getBytes(UTF_8)).toString()   // oak-commons UUIDUtils.generateUUID(String)
```

`nameUUIDFromBytes` is RFC 4122 version 3 **without a namespace**: MD5 of the
bytes, then `byte[6] = (byte[6] & 0x0f) | 0x30`, `byte[8] = (byte[8] & 0x3f) |
0x80`, rendered lowercase `8-4-4-4-12`. STORE: `slingshot1` →
`290a7bea-d266-3e74-8089-43386cbeebf6`, `interop-group` →
`185f6bef-cb05-38da-9e40-471411aa758b` (recomputed).

Consequences:

* IDs are unique **case-insensitively**: creating `Bob` when `bob` exists
  fails `checkValidId` (same content ID).
* `toLowerCase()` is Java's full Unicode lower-casing with the JVM default
  locale (special cases: `İ` U+0130 → `i̇`, final sigma in context). The
  image's default locale is assumed non-Turkish; this is **unverified** and
  §10 test U15 settles it.
* `UserValidator` requires `jcr:uuid` to equal this value for the
  authorizable's `rep:authorizableId` (codes 21/23, §5.1), so copying an
  authorizable (which rebuilds `jcr:uuid`, CE §5.6) always fails — first,
  though, on the unique `principalName` index (`OakConstraint0030`), because
  `IndexUpdate` runs before the security validators (CE §1.6).

### 2.5 Properties and children of a new authorizable

| Item | User | System user | Group |
| --- | --- | --- | --- |
| `jcr:primaryType` | `rep:User` | `rep:SystemUser` | `rep:Group` |
| `jcr:mixinTypes` | `[rep:AccessControllable]` (§2.7) | — | `[rep:AccessControllable]` |
| `jcr:uuid` | content ID | content ID | content ID |
| `jcr:created`, `jcr:createdBy` | yes | yes | yes |
| `rep:authorizableId` | id | id | id |
| `rep:principalName` | principal name | id | principal name |
| `rep:password` | if a password was given | never | — |
| `rep:policy` (`rep:ACL`) → `allow` (`rep:GrantACE`) | `rep:privileges = [jcr:all]` | — | `rep:privileges = [jcr:read]` |

(STORE shows exactly these rows.) Property order inside the node and the
order of child creation carry no meaning beyond what froe's writer does for
any node; the canonical digest is order-independent for properties.

### 2.6 Password hashing

`UserManagerImpl.setPassword(tree, id, pw, isImport = false)` **always**
hashes — a string that already looks like a hash is hashed again as a
plaintext password (only the importer, `isImport = true`, keeps a hash).
`PasswordUtil.buildPasswordHash(pw, config)`:

```
salt   = 8 bytes from new SecureRandom(), rendered as 16 lowercase hex chars
data   = UTF-8 bytes of (salt + pw)          // the hex string, then the password
bytes  = data; repeat 1000 times: bytes = SHA-256(bytes)
value  = "{SHA-256}" + salt + "-" + "1000" + "-" + lowercase-hex(bytes)
```

(`generateHash`: the iteration count is written only when `> 1`; a salt size
below 8 or iterations below 1 fall back to the defaults.) `rep:password` is a
STRING property; length 9 + 16 + 1 + 4 + 1 + 64 = 95 characters.

`rep:passwordLastModified` / `rep:pwd` are written only when
`Utils.canHavePasswordExpired(id, config)` and `setPasswordLastModified`
holds, which needs `passwordMaxAge > 0` or `initialPasswordChange = true`
(both off, §1.1): **never written** in this image.

`User.changePassword(pw)` (`UserImpl`): `null` → `RepositoryException`;
`onPasswordChange` (no-op); `PasswordHistory.updatePasswordHistory` (disabled,
size 0); `setPassword(…, false)` — a fresh salt every time.
`changePassword(pw, old)` first requires `PasswordUtil.isSame(stored, old)`.
`SystemUserImpl.changePassword` → `UnsupportedRepositoryOperationException`.

### 2.7 The access-control entry the action writes

`AccessControlAction.setAC(authorizable)` for a user (not `admin`/`anonymous`)
or a group: `acMgr.getApplicablePolicies(path)` yields an empty node-based
ACL; `addAccessControlEntry(principal, privileges)` returns true;
`acMgr.setPolicy(path, acl)` → `AccessControlManagerImpl.setNodeBasedAcl`:

1. `createAclTree`: the node is not yet access-controlled, so
   `jcr:mixinTypes` is set to `[rep:AccessControllable]` (or the value is
   appended to existing mixins — none exist on a new authorizable); then
   `TreeUtil.addChild(tree, "rep:policy", "rep:ACL")` (3-argument form, no
   autocreation).
2. `aclTree.setOrderableChildren(true)` → hidden `:childOrder = []`.
3. For entry 0: name `allow` (`Util.generateAceName`: `allow`/`deny`, suffixed
   with the index from 1 on), `TreeUtil.addChild(acl, "allow", "rep:GrantACE")`
   — the parent's `:childOrder` becomes `[allow]` (`AbstractMutableTree.addChild`);
   `rep:principalName` (STRING) = principal name; `rep:privileges` (NAMES) =
   `PrivilegeBitsProvider.getPrivilegeNames(bits)` = `[jcr:all]` (user) or
   `[jcr:read]` (group); no `rep:restrictions` child (no restrictions).

Committing this ACL makes **`PermissionHook`** (CE §3.7.3) write the
permission store — STORE shows, for `interop-member-two`,
`/jcr:system/rep:permissionStore/default/interop-member-two`
(`rep:numPermissions = 1`) → `-699202631` (`rep:accessControlledPath` = the
user's path) → `0` (`rep:isAllow = true`, `rep:privileges = [-1]`). That
hook is specified in [`write-access-control.md`](write-access-control.md)
(cited as **AC**): §3.7 "first policy on a node" for creation, "`remove-node`
of a subtree" and "`move`/`rename` of a subtree" for removal and moves; its
writes are not indexed (AC §3.7). The user-management operations that create,
move or remove a `rep:policy` — creating a user or group, removing or moving
one that carries its ACL — are therefore exact **only together with AC's
`PermissionHook` reproduction**; until froe implements it they stay refused
as **R-access-control** (§11 Q1).
Creating, moving and removing **system users** does not involve
`PermissionHook` (no ACL is written; principal-based policies are evaluated
from content, `PrincipalBasedAuthorizationConfiguration.getCommitHooks` is
empty, CE §1.5).

---

## 3. Group membership

### 3.1 Storage

`MembershipProvider` / `MembershipWriter` (`oak-core` `security/user/`). Only
**declared** membership is stored; inherited membership is computed at read
time and has no storage.

* A member is stored as its **content ID** (§2.4 — for an existing member
  `getContentID(Tree)` = its `jcr:uuid`, which is the same value) in a
  multi-valued **WEAKREFERENCE** property `rep:members`.
* The first 100 values live on the group node. Further values go to overflow
  nodes `rep:membersList` (`rep:MemberReferencesList`) → `0`, `1`, … (each
  `rep:MemberReferences`), each holding its own `rep:members` of at most 100
  values. Overflow nodes are created by `createMemberRefTree`:
  `addChild` + `jcr:primaryType` only; child name = the smallest
  non-negative integer, in decimal, not yet used as a child name of
  `rep:membersList` (`nextRefNodeName`). Neither type is orderable (CND), so
  no `:childOrder`.
* A legacy `rep:members` **child node** (deprecated `rep:Members`) is ignored
  by the writer.
* The CND value constraint `< 'rep:Authorizable'` on `rep:members` is never
  evaluated (`ReferenceConstraint` is a TODO, CE §5.1.4): a value need not
  name an existing node.

### 3.2 `Group.addMembers(String... ids)` (by ID)

`GroupImpl.updateMembers(false, ids)`:

1. `failedIds = SetUtils.toSet(ids)`; if the group is `everyone`
   (`EveryoneMembershipProvider.coversAllMembers`) every ID fails and nothing
   is written.
2. `updateMap = new HashMap<>(1 + (int)(ids.length / 0.75f))`
   (`MapUtils.newHashMap` → `CollectionUtils.ensureCapacity`).
3. For each ID in argument order: empty → `ConstraintViolationException("MemberId must not be null or empty.")`
   (thrown, batch fails); `isValidMemberId`: equal (`String.equals`, case
   sensitive) to the group's own ID → skipped (stays failed). With
   **`importBehavior = besteffort` no other check runs** — the member need
   not exist, may be a group creating a cycle, may be `everyone`, and a
   case-variant of the group's own ID adds the group to itself. Valid IDs are
   removed from `failedIds` and `updateMap.put(contentId(id), id)`.
4. `MembershipWriter.addMembers(groupTree, updateMap)` (below); IDs it reports
   (already members) go back into `failedIds`.
5. `onGroupUpdate(…)` — no group action is configured.

`MembershipWriter.addMembers(group, map)`:

1. Visit the group node, then each child of `rep:membersList` in
   `Tree.getChildren()` order, while `map` is non-empty. For a tree with a
   `rep:members` property: walk its values in order; each value found in `map`
   is removed from `map` (that ID "failed": already a member); count the
   values walked (`numRefs`) — the walk stops early when `map` becomes empty.
   If `numRefs < bestCount` (initially 100), this tree becomes the best
   candidate (strict `<`: the first tree with the minimum count wins).
2. If `map` is empty, nothing is written.
3. Otherwise, start a builder:
   * no candidate (no `rep:members` anywhere, or all have ≥ 100 values): if the
     group node has no `rep:members` property, target = group node, else
     target = a new overflow node; builder = empty WEAKREFERENCE array; count 0;
   * else builder = copy of the candidate's values; count = its `numRefs`.
4. If `count + map.size() ≤ 100`: append the keys of `map` **in
   `HashMap` iteration order** and set the property on the target.
5. Otherwise repeat while `map` is non-empty: `s = new HashSet<>()`; take keys
   from `map`'s iterator in iteration order (removing each from `map`) while
   `count < 100`; append the elements of `s` **in `HashSet` iteration
   order**; set the property on the target; if `map`'s iterator still has
   keys, target = a new overflow node, builder = empty, count = 0.

**Java hash-order emulation** (the order of values is content, so froe must
reproduce it): `HashMap`/`HashSet` of `String` keys, Java 8+ semantics.

* `hash(k) = h ^ (h >>> 16)`, `h = String.hashCode()` over UTF-16 code units
  (`h = 31*h + c`, 32-bit wrapping).
* Table size `n` is a power of two: `new HashMap<>(c)` allocates
  `tableSizeFor(c)` (smallest power of two ≥ c, min 1) on the first put;
  `new HashSet<>()` allocates 16. After an insertion makes `size >
  0.75·n`, the table doubles. Inserting into a bucket that already holds 8
  entries (so it would hold 9) triggers `treeifyBin`: if `n < 64` the table
  doubles instead; otherwise the bucket becomes a red-black tree.
* Iteration: buckets in ascending index `hash & (n-1)`; within a bucket,
  insertion order of the surviving entries (appends at the tail; resizing
  splits a bucket preserving relative order; removal unlinks; re-putting an
  existing key keeps its position).
* **Tree bins** (*correction, plan 0012*: formerly refused as
  R-um-hash-order): a bucket that would hold a ninth entry in a table of
  at least 64 becomes a red-black tree bin. Its iteration still follows
  the entries' `next` links, with the balanced root moved to the front
  (`moveRootToFront`) and each later insertion linked directly after its
  tree parent (`putTreeVal`); the tree orders by spread hash, then by
  `String.compareTo`. Two distinct strings never compare equal, so
  `tieBreakOrder` (and with it `System.identityHashCode`) never decides an
  order: the result is deterministic, and `crate::java_hash` replays it.
  `MembershipWriter`'s first loop removes with `HashMap.remove` (which may
  untreeify a shrunken bin or move its root); the chunk loop removes
  through the iterator (`movable = false`, so the remaining keys keep
  their link order). Pinned by the image's JDK 21.0.10 for a 60-ID map, a
  150-ID map with an overflow chunk, and a 30-name impersonator set
  (`users::tests::membership`, `users::tests::calls`).

For an unchanged `rep:membersList`, `Tree.getChildren()` yields the stored
child map's order (the segment `MapRecord` iteration order froe's reader
already produces). Once the batch changed it, `getChildren()` is the
session builder's `getChildNodeNames()` (`write-session-semantics.md`
§4.3–§4.4): the untouched children in stored order, then the touched ones
in Java `HashMap` order — since the last root flush: a query with pending
changes flushes (§2.3), and the group lookup of an operation on a group
the batch did not create is one, so only what that operation itself
touched counts. A tie at the minimum count goes to the first of them in
that order (*correction, plan 0012*: formerly refused as
R-um-member-tiebreak; U16's lookup flush observed with JspRun T1, plain
Oak 1.90.0 with `importBehavior` `besteffort`: `0` takes the member).

### 3.3 `Group.addMember(Authorizable)` (by object)

`GroupImpl.internalAddMember`: returns false without writing if the member is
not an Oak authorizable, the group is `everyone`, the member is `everyone`, or
the member is the group itself; if the member is a group and
`member.isMember(this)` (inherited, cycle) → `ConstraintViolationException`;
then `MembershipWriter.addMember(group, member.jcr:uuid)` — one value, no hash
order. The member must exist (it is an object). froe offers the by-ID form
(§9); the by-object form is reachable as a one-element `add-members` except
for its cycle and existence checks (§11 Q4).

### 3.4 Removing members

`Group.removeMembers(String... ids)` → same steps 1–3 (besteffort), then
`MembershipWriter.removeMembers`: visit the group node then each overflow
node in order while IDs remain; for each tree with `rep:members`, remove
every value equal to a remaining content ID (first occurrence,
`PropertyBuilder.removeValue(Object)`), dropping that ID from the map; if the
property becomes empty: **on the group node the property is removed; an
overflow node is removed entirely** (`rep:membersList` itself stays, even
empty); otherwise the property is rewritten with the remaining values in
their stored order. IDs not found are reported failed; nothing else changes.
Removal is order-independent (no hash order involved).
`Group.removeMember(Authorizable)` is the one-ID case.

---

## 4. Other authorizable operations

### 4.1 `Authorizable.setProperty` / `removeProperty` with relative paths

`AuthorizablePropertiesImpl`:

* `relPath` must be non-empty, not absolute, and mappable; `..`/`.` are
  resolved element by element.
* **set** (`value == null` means remove): `name` = last element; if there is
  an intermediate path, resolve it from the authorizable node; if it exists
  it must be the node itself or a descendant (`RepositoryException`
  otherwise); if it does not exist it is created with
  `Utils.getOrAddTree(userTree, relPath, nt:unstructured)` — **3-argument
  `addChild`: `jcr:primaryType` only, no autocreated items and no
  `:childOrder`**, unlike a session `addNode`, which would make the
  orderable `nt:unstructured` node carry `:childOrder` (CE §5.4). Then
  `checkProtectedProperty`: `ReadOnlyNodeTypeManager.getDefinition(parent,
  property, false)` — no matching definition → `ConstraintViolationException`;
  protected → `ConstraintViolationException("Attempt to set an protected
  property …")`. The value is stored as given (`PropertyStates.createProperty(name, value)`)
  — **no conversion to the definition's required type** (the session layer
  would convert, CE §2).
* **remove**: the property must exist and be an *authorizable property*: its
  definition is not protected, and if it sits directly on the authorizable
  node, its definition must be declared by a type that is `rep:Authorizable`
  (i.e. the residual `- *` definitions) — so `jcr:created` cannot be removed
  through the API (`ConstraintViolationException`); returns false if absent.
  Emptied intermediate nodes are not removed.

### 4.2 `User.disable(reason)`

`UserImpl.disable`: `admin` → `RepositoryException`; `anonymous` allowed
(`allowDisableAnonymous = true`); `reason != null` → `rep:disabled` (STRING)
= reason (an empty string disables too); `reason == null` → remove
`rep:disabled` if present, else no write. System users can be disabled.

### 4.3 Impersonation

`ImpersonationImpl`:

* `grantImpersonation(principal)`: the principal must be valid — for a
  `TreeBasedPrincipal` (the principal object of an authorizable, e.g. one
  created earlier in the session) looked up through its tree, otherwise
  through `PrincipalManager.getPrincipal(name)` (committed index state); it
  must exist, must not be a group principal, must not be the admin's
  principal; it must not be the user's own `rep:principalName`. Invalid →
  returns false, **nothing written**. Then the set is rebuilt:
  `s = new HashSet<>()`; add each stored `rep:impersonators` value in stored
  order; add the new name; if it was new, write `rep:impersonators` (STRINGS)
  = `s` **in `HashSet` iteration order** (§3.2 rules) — existing values may
  be re-ordered by this rewrite.
* `revokeImpersonation(principal)`: no validation; rebuild `s` the same way;
  if the name was present, remove it and write `s` in hash order, or remove
  the property when `s` is empty; otherwise no write.

### 4.4 `Authorizable.remove()`

`AuthorizableImpl.remove`: a user whose ID is `admin` → `RepositoryException`;
`onRemove` (no-op); `getTree().remove()`. Removed: the authorizable node and
its whole subtree — `rep:pwd`, `.tokens` and every token, `rep:cache`,
profile nodes, `rep:membersList`, `rep:policy`, `rep:principalPolicy`.
**Not touched**: `rep:members` values naming it in other groups (weak
references stay dangling, and stay in those groups' reference-index and
`repMembers` entries), ACEs elsewhere naming its principal,
`rep:impersonators` values naming it, and now-empty intermediate folders.
Hooks: `UserValidator` checks only that the removed node is not the admin
(code 27); `CacheValidator` and `TokenValidator` allow deletions;
`PermissionHook` removes the permission entries of a contained `rep:ACL`
(§2.7 dependency); `PrincipalPolicyValidator.childNodeDeleted` requires
`jcr:modifyAccessControl` on each removed entry's `rep:effectivePath`, which
an admin has; `ReferenceEditor` refuses if a **hard** `REFERENCE` anywhere
points at a removed `jcr:uuid` (`OakIntegrity0001`, CE §5.2).

---

## 5. What the hooks check (admin session)

### 5.1 `UserValidator`

`oak-core` `security/user/UserValidator.java`. The root validator is a bare
`UserValidator`; every child validator is wrapped in
`VisibleValidator(…, true, true)` (hidden items skipped). For a node whose
**after** primary type is `rep:User`, `rep:SystemUser` or `rep:Group`
(`UserUtil.getType`):

| Code | Trigger |
| --- | --- |
| 20 | `rep:disabled` **added** to a node that is a `rep:User` (exact type) with `rep:authorizableId` (or unescaped node name) equal to `admin` |
| 21 | `jcr:uuid` **added** with a value ≠ content ID of the node's ID |
| 22 | `rep:principalName` or `rep:authorizableId` **changed** |
| 23 | `jcr:uuid` **changed** to a value ≠ content ID |
| 24 | `rep:password` **changed** (user types only) to a value `PasswordUtil.isPlainTextPassword` accepts as plain (not `{alg}…` with a known algorithm) — not checked when the property is *added* |
| 25 | `rep:password`, `rep:principalName` or `rep:authorizableId` **deleted** |
| 26 | an added authorizable node without `rep:principalName` |
| 27 | a deleted child that is a user or group whose ID is `admin` and whose type is exactly `rep:User` — checked for every deleted node, also inside deleted folders (deleted non-authorizable subtrees are descended) — so **the admin cannot be removed, moved or renamed**, nor a folder containing it |
| 28 | an added authorizable not strictly below its root (`/home/users`, `/home/groups`, or `/home/users/system` for `rep:SystemUser`; `Text.isDescendant`, segment-wise) |
| 29 | an added authorizable with **any** ancestor below the repository root (so `/home` too) whose primary type is not `rep:AuthorizableFolder` |
| 32 | an added `rep:SystemUser` with `rep:password` |
| 33 | an added `rep:SystemUser` with a `rep:pwd` child |

"Added" includes the destination of a move or rename and every node of an
added subtree. A `jcr:primaryType` change to an authorizable type validates
the node as added (codes 26, 28, 29, 32, 33). The validator does not descend
into a deleted user or group.

### 5.2 `CacheValidator`

`oak-core` `security/user/CacheValidatorProvider.java`. A non-system session
(the admin is not `SystemPrincipal`) fails with **`OakConstraint0034`** on:
any property added or changed on a node named `rep:cache` or of type
`rep:Cache` (or a subtype); any added child that is, or is below, such a node;
any changed child that is such a node before or after, or is below one.
**Deletion is allowed**: removing a `rep:cache` node (whole) or a subtree
containing one. Deleting a property *inside* the cache changes the cache
node → 34. Moving or copying a subtree containing a cache → 34 (it is added).

### 5.3 `TokenValidator`

`oak-core` `security/authentication/token/TokenValidatorProvider.java`.
`CommitMarker.isValidCommitInfo` is true only for the token provider's own
commits, so for froe and the admin JSP:

| Code | Trigger |
| --- | --- |
| 63 | `rep:token.key` or `rep:token.exp` **added** anywhere (including in added, moved or copied subtrees); `rep:token.exp` changed; any added or changed node of type `rep:Token` (adding a token, changing anything inside one) |
| 61 | `rep:token.key` changed |
| 62 | `jcr:primaryType` changed to `rep:Token` |
| 69 | the primary type of a `.tokens` node changed away from `rep:Unstructured` |
| 64 | an added or changed `.tokens` node not strictly below `/home/users` |
| 68 | an added or changed `.tokens` node whose parent is not exactly `rep:User` (so not under a `rep:SystemUser`) |

Allowed: removing token nodes, `.tokens` nodes, or subtrees containing them;
adding an empty `.tokens` node (any type — a non-`rep:Unstructured` type is
only logged) under a `rep:User` in `/home/users`; adding non-token children
inside `.tokens`. Moving or renaming a user that has tokens re-adds them →
63.

### 5.4 `ExternalIdentityValidator`

`oak-auth-external` `.../impl/principal/ExternalIdentityValidatorProvider.java`.
Active (CE §1.5); `protectExternalId` = `true` (DS default, not configured);
the admin is not a system principal (`SystemPrincipalConfig`). The validator
tracks whether the property's node is **new** (reached through
`childNodeAdded`) or **existing** (`childNodeChanged`, or the root):

| Case | Result |
| --- | --- |
| `rep:externalPrincipalNames` added, changed or deleted, anywhere, new node or not | **70** |
| `rep:externalId` added on an **existing** node, or changed | **74** |
| `rep:externalId` added on a **new** node (`add-node`, destination of `move`/`rename`, `copy`) | allowed if a single STRING, else **75** |
| `rep:externalId` deleted while the node (after) still has `rep:externalPrincipalNames` | **73** |
| `rep:externalId` deleted otherwise | **74** |
| a node carrying either property removed, alone or in a subtree | allowed (`childNodeDeleted` returns null) |

So a move or rename of a subtree carrying `rep:externalPrincipalNames` is
refused (70); one carrying only `rep:externalId` is allowed; a copy of
`rep:externalId` passes the validator but duplicates the value in the
synchronous unique index `externalId` → `OakConstraint0030`.

### 5.5 `PrincipalPolicyValidator`

For system users' `rep:principalPolicy` (`oak-authorization-principalbased`
`impl/PrincipalPolicyValidatorProvider.java`): on removal of an entry it
checks `jcr:modifyAccessControl` at the entry's `rep:effectivePath` (an admin
has it); on addition (move destination) it validates the policy's name,
parent mixin, entries' `rep:effectivePath`/privileges and the same
permission. No hook writes anything for principal-based content. Removing or
moving a system user with its principal policy is therefore **reproducible**
as plain tree operations; CE's R-access-control is narrowed accordingly
(§8).

### 5.6 Admin session elsewhere

`PermissionValidator` passes everything for the admin (CE §3.8).
`TypeEditor` and `NameValidator` apply as for any content (CE §3.4, §5.1,
§5.3).

---

## 6. What the session layer allows on authorizable content

froe's generic operations are specified as JCR session calls (CE §2). Inside
authorizable subtrees — and, strictly, everywhere — the session refuses
before any hook runs:

### 6.1 Protection rules (`oak-jcr`)

* **set property** — `NodeDelegate.setProperty(state, exactTypeMatch, false)`:
  an existing property of the other arity → `ValueFormatException`; no
  matching definition (`findMatchingPropertyDefinition`) →
  `ConstraintViolationException`; **matching definition protected →
  `ConstraintViolationException("Property is protected")`**; then the value is
  converted to the definition's required type. The node itself must not be
  protected (`ItemImpl.ItemWriteOperation.checkPreconditions`).
* **remove property** — `PropertyImpl.remove` precondition
  `PropertyDelegate.isProtected` → `NodeDelegate.isProtected(name, type)`: the
  name is in an effective type's `rep:protectedProperties`, or a matching
  protected residual definition exists → `"Item is protected."`.
* **add node** — the node `addNode` is called on must not be protected; the
  **child's own definition is not checked for protection** (neither
  `NodeImpl.addNode` nor `NodeDelegate.addChild` does), and `TypeEditor` does
  not check it either (CE §5.1.5). Autocreated items follow `TreeUtil.addChild`.
* **remove node** — `NodeImpl.remove` precondition: the node is not
  protected (`NodeDelegate.isProtected`: its name is in the parent's
  `rep:protectedChildNodes` or a protected residual child definition
  matches).
* **move / rename** — `SessionImpl.move`: `checkProtectedNode` on the
  **source parent and the destination parent** only; the moved node itself
  may be protected.
* **set mixins** — the node must not be protected.

### 6.2 What that means for user content

Protected items (CND):

| Type | Protected properties | Protected child nodes |
| --- | --- | --- |
| `rep:Authorizable` | `rep:principalName`, `rep:authorizableId`; via `mix:referenceable` `jcr:uuid`; via `mix:created` `jcr:created`, `jcr:createdBy` | — (residual `+ * (nt:base) = nt:unstructured` unprotected) |
| `rep:User` | + `rep:password`, `rep:disabled`, `rep:impersonators` (`rep:Impersonatable`) | `rep:pwd` |
| `rep:Group` (`rep:MemberReferences`) | + `rep:members` | `rep:members` (legacy), `rep:membersList` |
| `rep:Password`, `rep:Token`, `rep:Cache` (`rep:UnstructuredProtected`) | every property (protected residuals) | every child (`rep:Token`: none defined; `rep:Cache`: protected residual) |
| `rep:MemberReferencesList` | — | every child |
| `rep:AccessControllable` / `rep:PrincipalBasedMixin` | — | `rep:policy` / `rep:principalPolicy` |

Combining §5 and §6.1, Oak (admin session) **accepts**:

* setting or removing any unprotected property on an authorizable node or
  below it (profile properties, `rep:`-prefixed names that match the residual
  definition, `rep:externalId` on a node the batch adds);
* adding any child node under an authorizable or its descendants (profile,
  preferences), including — because child protection is unchecked — an
  empty `rep:pwd` (`rep:Password`) under a `rep:User` (a system user: code 33),
  an empty `rep:membersList` under a group, and a `.tokens` node under a
  `rep:User` in `/home/users`;
* removing an authorizable node (other than the admin), a folder not
  containing the admin, a profile subtree, `.tokens`, a token, `rep:cache`;
* moving or renaming an authorizable (other than the admin, without tokens
  or a cache, with an ACL only once `PermissionHook` is reproduced) to a
  place that passes codes 28/29; moving a protected node whose parents are
  not protected (e.g. a group's `rep:membersList` elsewhere) — then judged
  by the hooks alone;
* adding mixins to an authorizable (not `rep:AccessControllable`/
  `rep:PrincipalBasedMixin`, CE R-access-control; not `mix:versionable`, CE
  R-version);
* adding `rep:AuthorizableFolder` nodes wherever `TypeEditor` allows them.

and **refuses**:

* `set`/`remove-property` of any protected item above (session); this is how
  `rep:password`, `rep:disabled`, `rep:impersonators`, `rep:members`,
  `rep:principalName`, `rep:authorizableId`, `jcr:uuid`, `jcr:created`,
  `jcr:createdBy` become reachable only through the API (§9);
* `remove-node` of `rep:pwd`, `rep:membersList` or its children,
  `rep:policy`, `rep:principalPolicy`, and of anything below a protected node;
* `add-node` below a protected node (`rep:pwd`, `rep:membersList`, a token,
  the cache);
* `add-node` of a node of type `rep:User`, `rep:SystemUser` or `rep:Group`:
  the session cannot set the protected mandatory `rep:principalName`, so
  `TypeEditor` fails the mandatory check, and the autocreated random
  `jcr:uuid` fails code 21 — always refused;
* `copy` of an authorizable or of a subtree containing one (code 21, met
  after the unique `principalName` index's 30, CE §1.6), of a
  token (63), of a cache (34), of `rep:externalPrincipalNames` (70);
* every code of §5.

**The session-protection check is not part of froe's generic operations
today** (CE §5.1.5 states it is a session-layer rule and froe's
`TypeEditor` reproduction does not apply it). Lifting R-authorizable without
adding it would let froe write protected user properties Oak's session never
writes. §8 makes it a precondition; §11 Q6 asks whether to apply it
repository-wide.

### 6.3 Same-batch visibility

A batch is one session and one `save()`. froe resolves authorizables against
the batch's transient state. Where Oak's index-backed lookups (§2.2, §4.3)
would not see a transient change, the outcome is still equal:

| Sequence in one batch | Oak | froe |
| --- | --- | --- |
| create X, then an operation on X by ID | the JSP holds the object `createUser` returned — a valid call sequence; looking it up again by ID would return null | resolves X to the object created earlier — equivalent to holding it |
| create X twice (or `X` and `x`) | both creations pass, commit fails on the `uuid`/`authorizableId` unique index (`OakConstraint0030`) | refuse at plan time, naming the unique index |
| create a principal P twice | commit fails on `principalName` (0030) | refuse at plan time |
| remove X, then create X | both pass; the commit removes and re-adds the `uuid` entry | allowed |
| remove X, then an operation on X | no object to call it on | refuse: no such authorizable |
| grant impersonation to a principal created earlier in the batch | valid only through the created object's `TreeBasedPrincipal` | allowed (models passing the object) |

---

## 7. Index effects

All indexes involved are ordinary property-family definitions froe already
maintains (CE §4, IPS); nothing user-specific is needed beyond writing the
right nodes. Synchronous definitions in the image that user content touches
(STORE `/oak:index`, created by `UserInitializer`, Oak's `InitialContent` and
`ExternalIdentityRepositoryInitializer`):

| Definition | Kind | Keys from user content |
| --- | --- | --- |
| `uuid` | property, unique, `jcr:uuid` | every authorizable, `rep:Token` |
| `authorizableId` | property, unique, `rep:authorizableId`, `declaringNodeTypes = [rep:Authorizable]` | every authorizable |
| `principalName` | property, unique, `rep:principalName`, `[rep:Authorizable]` | every authorizable (not ACEs) |
| `repMembers` | property, `rep:members`, `[rep:MemberReferences]` | groups and overflow nodes (`rep:Group` is a subtype) |
| `acPrincipalName` | property, `rep:principalName`, `[rep:DenyACE, rep:GrantACE, rep:ACE]` | the ACE of §2.7 |
| `nodetype` | property, `jcr:primaryType`, `jcr:mixinTypes`, all nodes | `rep:AuthorizableFolder`, `rep:User`, `rep:SystemUser`, `rep:Group`, `rep:AccessControllable`, `rep:ACL`, `rep:GrantACE`, `rep:MemberReferencesList`, `rep:MemberReferences`, … |
| `reference` | reference | `rep:members` values under `:weakreferences` (weak; no integrity check) |
| `externalId` | property, unique, `rep:externalId` | external users |
| `externalPrincipalNames` | property, `rep:externalPrincipalNames` | external users |

Asynchronous: `counter` and `lucene` (and any `async` definition) — **left to
the lane** (CE §3.6). A sync definition the user added over profile
properties is maintained like any other.

Per operation: creation adds entries in `uuid`, `authorizableId`,
`principalName`, `nodetype` (folders, node, mixin, ACL, ACE) and
`acPrincipalName`; membership changes add/remove `repMembers` keys and
`:weakreferences` entries (and `nodetype` for overflow nodes); removal
removes every entry of the removed subtree, leaving other groups' entries for
the removed member untouched; password, disable and impersonation touch no
image definition. The unique definitions fail the commit with
`OakConstraint0030` on a duplicate key (CE §4.3).

---

## 8. froe's disposition

### 8.1 Replacing R-authorizable

R-authorizable (CE §3.8) is replaced by:

1. **Session protection** (§6.1) applied to every generic operation whose
   path is at or below a node of type `rep:Authorizable` (or subtype),
   `rep:AuthorizableFolder`, `rep:Token`, `rep:Cache`, or named `.tokens` /
   `rep:cache`: refuse as **R-protected**, naming the item and the session
   rule.
2. **Reproduced validators**: `UserValidator` (§5.1), `CacheValidator` (§5.2),
   `TokenValidator` (§5.3), `ExternalIdentityValidator` (§5.4),
   `PrincipalPolicyValidator` for admin (§5.5) — refuse as **R-user-validator**
   with Oak's code, path and message, evaluated over the batch's diff exactly
   as CE §2 describes it (moves are delete + add; subtree operations reach
   every node).
3. **R-access-control** stays for every `rep:ACL`/`rep:ACE` effect (creating
   users and groups, moving or removing ones that carry `rep:policy`) until
   AC's `PermissionHook` reproduction is implemented (§11 Q1); it is **narrowed**
   to exclude principal-based content (`rep:PrincipalPolicy`,
   `rep:PrincipalEntry`, `rep:PrincipalBasedMixin`) moved or removed as part
   of a system user or its folder, since no hook writes for it (§5.5).
   Creating, editing or removing principal-based entries themselves keeps the
   CE refusal (their creation goes through the access-control manager, not
   user management).

### 8.2 Replacing R-external-identity

R-external-identity is replaced by the exact table of §5.4: allow adding
`rep:externalId` (single STRING) on nodes the batch adds and allow removing
nodes or subtrees carrying either property; refuse everything else with Oak's
code. The `externalId` unique index is maintained as any unique index.

### 8.3 Reproduced randomness

Oak's results contain four random or environment-derived values. froe
produces a value from the same set of possible outcomes:

| Value | Oak | froe default | Pinning field (§9) |
| --- | --- | --- | --- |
| node name | 21 chars, uniform over the 64-char alphabet, `SecureRandom` | the same, from the OS CSPRNG | `nodeName`: must match `^[A-Za-z0-9_-]{21}$` |
| password salt | 8 bytes, `SecureRandom` | the same | `passwordHash` |
| `jcr:created` | JVM clock, default zone (UTC in the image), ms | apply-time clock in UTC, `…sss Z` form | `created` (a `Date` value) |
| `jcr:createdBy` | session user ID | `admin` | `createdBy` |

Every pinned value is one Oak can produce, so a pinned result is a possible
Oak outcome; the pins exist to make interop comparison byte-exact (§10).

---

## 9. Proposed operations

Field style follows [`docs/content-edits.md`](../content-edits.md):
`op`, JSON values in froe's typed form, paths in normalized Oak form. An
authorizable is addressed by `id` (its path is random); resolution follows
§6.3 — an authorizable created earlier in the batch, otherwise `getAuthorizable(id)`
over the committed and transient state (content ID → `jcr:uuid` →
node of type `rep:User`/`rep:SystemUser`/`rep:Group`). A wrong type
(`group` naming a user) is refused as Oak's `getAuthorizable(id, Group.class)`
fails (`AuthorizableTypeException`).

| `op` | Fields | Exact JCR/Jackrabbit equivalent | Effect (section) |
| --- | --- | --- | --- |
| `create-user` | `id`; optional `password` (string) **or** `passwordHash`; optional `principal` (default `id`); optional `intermediatePath`; optional pins `nodeName`, `created`, `createdBy` | `userManager.createUser(id, password, principal, intermediatePath)` (`password` null when absent) | §2.2–2.7 |
| `create-system-user` | `id`; optional `intermediatePath`; pins `nodeName`, `created`, `createdBy` | `userManager.createSystemUser(id, intermediatePath)` | §2.2–2.5 |
| `create-group` | `id`; optional `principal` (default `id`); optional `intermediatePath`; pins | `userManager.createGroup(id, principal, intermediatePath)` | §2.2–2.7 |
| `add-members` | `group` (ID); `members` (array of IDs, non-empty strings) | `group.addMembers(members…)` | §3.2 |
| `remove-members` | `group`; `members` | `group.removeMembers(members…)` | §3.4 |
| `set-password` | `id`; `password` **or** `passwordHash` | `user.changePassword(password)` | §2.6 |
| `disable-user` | `id`; `reason` (string, or `null` to enable) | `user.disable(reason)` | §4.2 |
| `grant-impersonation` | `id`; `principal` (name) | `user.getImpersonation().grantImpersonation(p)` where `p` is the named principal (the authorizable's own principal object if created in the batch) | §4.3 |
| `revoke-impersonation` | `id`; `principal` | `…revokeImpersonation(new PrincipalImpl(principal))` | §4.3 |
| `set-authorizable-property` | `id`; `property` (relative path, e.g. `profile/email`); `value` | `authorizable.setProperty(property, value)` (single or array by the value's shape) | §4.1 |
| `remove-authorizable-property` | `id`; `property` | `authorizable.removeProperty(property)` | §4.1 |
| `remove-authorizable` | `id` | `authorizable.remove()` | §4.4 |

`set-impersonators` (a target set) is deliberately not offered: Oak has no
such call, and a sequence of grants and revokes produces an order that
depends on the sequence (§4.3). A `test` precondition (`property` +
`equals`/`absent`) on the resolved path is not possible without the path;
`test` gains an optional `authorizable` field naming an ID in place of
`path` (`exists`, or `property` relative to the authorizable).

**Outcomes Oak reports without throwing.** `addMembers`/`removeMembers`
return failed IDs; `grantImpersonation`/`revokeImpersonation` and
`removeProperty` return false; `disable(null)` on an enabled user writes
nothing. froe performs exactly the same (no) write and **reports** these in
its output, without failing the batch (§11 Q4).

**Passwords.** `password` carries plaintext and is hashed at apply time with
§2.6 and a fresh salt — the only form the UserManager API takes.
`passwordHash` carries a precomputed value and is accepted only in the
configured shape `^\{SHA-256\}[0-9a-f]{16}-1000-[0-9a-f]{64}$` (what §2.6
can produce for some password and salt), stored verbatim. froe never prints
either value (`--dry-run` and `--output json` show `rep:password` as
`<hash>`). Consequence for comparison: two applications of the same
plaintext differ in salt and digest, exactly as two Oak calls do; equality
is checked by verification (`isSame`) or by pinning (§10).

**What each op refuses** (beyond §5–§6): the API exceptions of §2.2, §2.3,
§2.6 (`password` null is impossible by construction; `set-password` on a
system user → `UnsupportedRepositoryOperationException`), §4.1–4.4 —
each refused at plan time, naming the API rule.

---

## 10. Interop proof

The `content_edit` phase (`crates/froe-cli/tests/interop/phase_content_edit.rs`)
already applies one batch through froe and the same calls through a JSP probe
in a booted Sling, then compares the digest lines of the edited area. The
user-management proof extends it:

**Probe.** New probe operations, one per §9 row, implemented with
`((org.apache.jackrabbit.api.JackrabbitSession) s).getUserManager()` and the
`Authorizable`/`User`/`Group`/`Impersonation` API, objects created earlier in
the batch kept in a map by ID (that is the §6.3 equivalence), one
`s.save()`. Principals are passed as an anonymous `java.security.Principal`
with the given name, or the created authorizable's `getPrincipal()`. The
probe reports `failed` sets and boolean results so both sides' reports can be
compared.

**Run Oak first, then pin froe.** Apply the batch to Oak's copy; read each
created authorizable's node name (via `froe get` over `/home` matched by
`rep:authorizableId`), `jcr:created` and `rep:password`; append them to
froe's batch as `nodeName`, `created`, `passwordHash`; apply to froe's copy.
Then compare **all** digest lines that name `/home`, the touched index
definitions of §7 (`uuid`, `authorizableId`, `principalName`, `repMembers`,
`nodetype`, `acPrincipalName`, `reference`, `externalId`) and — once AC's
`PermissionHook` is implemented — `/jcr:system/rep:permissionStore` (whose
hash-node names derive from the pinned path), with only `:count_*`
removed. No other masking: every remaining difference is a defect.

**Unpinned run.** The same batch without pins, compared after substituting
each authorizable's folder/name path segments and `jcr:created`; plus
assertions that every new name matches `^[A-Za-z0-9_-]{21}$`, sits in the
folder named by its first character, `jcr:created` lies within the apply
window, and each `rep:password` verifies against its plaintext with §2.6.

Cases (each its own batch unless joined; IDs prefixed `froe-um-`):

| # | Batch | Proves |
| --- | --- | --- |
| U1 | `create-system-user` (no path); `create-system-user` with `intermediatePath: "system/froe"` | system-user placement, no ACL, no depth folder (doable before Q1) |
| U2 | `create-user` with password; `create-user` without password, `principal` ≠ id, `intermediatePath: "froe/people"`; `create-user` with absolute `/home/users/froe/abs` | §2.3 placement, §2.6 hash, §2.7 ACL (needs Q1) |
| U3 | `create-group`; `add-members` with five IDs in one call: two existing users, one created earlier in the batch, one non-existent, one case-variant of the group's own ID | besteffort semantics, HashMap order of five values |
| U4 | group with 98 members (built in setup), then `add-members` of 7 | overflow: fill to 100, `rep:membersList/0` in HashSet order |
| U5 | `add-members` of 250 IDs to a new group | several overflow nodes `0`,`1`; empty-candidate path |
| U6 | `remove-members` emptying an overflow node and the group's own property | node removal vs property removal, `rep:membersList` kept |
| U7 | `set-password` on an existing user (pinned to Oak's hash) | rewrite only `rep:password` |
| U8 | `disable-user` with a reason; later batch `disable-user` with `null` | `rep:disabled` add/remove |
| U9 | `grant-impersonation` of three principals, then `revoke-impersonation` of the middle one | HashSet order and re-ordering rewrite |
| U10 | `set-authorizable-property` `profile/email` and `profile/address/city`, then on the node itself; `remove-authorizable-property` | intermediate `nt:unstructured` **without** `:childOrder`; type kept as given |
| U11 | generic ops: `set` of an unprotected property on a user node; `add-node` `preferences` (`nt:unstructured`) under a user; `move` a system user to another folder below `/home/users/system`; `rename` it; `remove-node` of an (added-in-setup) `.tokens` node | R-authorizable lifted exactly where Oak allows |
| U12 | `remove-authorizable` of a system user with a principal policy that is a member of a group | subtree removal, dangling `rep:members` value kept, index entries |
| U13 | `remove-authorizable` X then `create-user` X in one batch | §6.3 |
| U14 | `add-members` making a cycle (group A in B, B in A) | besteffort accepts cycles |
| U15 | `create-user` with id `Ünïcødé-ΣΑΣ` and one with `İd` | `toLowerCase` and content ID under the image's locale |
| U16 | group with 100 values on its node and overflow nodes `0` (99), `1` (98) built in setup; then one batch removes a member from `0` and adds one | the addition's group lookup flushes the root first, so the stored order holds and `0` takes the member (§3.2) |
| U17 | `add-members` of 60 IDs, nine of whose content IDs share a bucket of 128; of 150 IDs, twelve sharing a bucket of 256 | `HashMap` and overflow-chunk `HashSet` tree bins (§3.2) |
| U18 | 30 `grant-impersonation`s, ten of whose principal names share a bucket of 64, then three revocations | the impersonators' `HashSet` tree bin and its rewrite order (§4.3) |
| U-cut-second | two `create-group`s under `/home/groups😀abc` (the groups root a leaf map) | the second creation's lookup flushes; refused by both with `OakConstraint0001` on the mirrored group (§2.3) |
| U-cut-flushed-existing | a `create-group` under `/home/groups😀abc`, then one in an existing folder | the second lookup's flush, then one changed child: a diff record over the flushed leaf finds no `?abc`, so `VersionEditor` mirrors the cut folder into an empty one; refused by both with `OakConstraint0021` (§2.3) |
| U-cut-flushed | a `create-group` under `/home/groups😀abc`, then one in a new folder | the second lookup's flush and the commit's leaf rebuild: saved, the group at `/home/groups/?abc/…` (§2.3). With a default folder (the random node name's first character) Oak's own outcome follows that draw — an existing folder refuses as above — so both cases name the folder |
| U-cut-alone | the last users case: every child of `/home/groups` removed and a group created under `/home/groups😀abc` | the cut folder as the root's only child, a template: saved; the probe reports the path each created object had, since the save disconnects it (§2.3) |

Refusals (both sides refuse; froe's head unchanged — the existing
`assert_refusals_leave_the_head` pattern): duplicate ID by case
(`froe-um-x`, `FROE-UM-X`); existing principal; user principal `everyone`;
system user with `intermediatePath: "elsewhere"`; `remove-authorizable admin`;
`disable-user admin`; `move` of the admin node (27); `move` of a user into
`/home/groups/…` (28); `move` of a user under a non-folder (29); generic `set`
of `rep:password` and `rep:disabled` (session); generic `remove-property`
`rep:authorizableId` (session); `add-node rep:cache` under a user (34);
`set` `rep:token.key` anywhere (63); `add-node .tokens` under a system user
(68); `set` `rep:externalPrincipalNames` (70); `set` `rep:externalId` on an
existing node (74); `copy` of a user (30, the unique `principalName` index
before 21); `add-node` of type `rep:User`;
`set-password` on a system user.

---

## 11. Questions for the user

1. **Sequence with `PermissionHook`.** Every user and group the image
   creates gets an ACL (§2.7), so `create-user`, `create-group`, and removing
   or moving a non-system authorizable are exact only if froe also writes the
   permission store as AC §3 specifies. *Recommended:* implement AC's
   `PermissionHook` first (or in the same plan) and, until it lands, ship the
   operations that need no ACL
   (`create-system-user`, membership, password, disable, impersonation,
   authorizable properties, removal and moves of system users, generic
   profile edits), keeping the ACL-bearing ones refused by name.
2. **Pinning fields** (`nodeName`, `created`, `createdBy`, `passwordHash`):
   offer them publicly or only for tests? *Recommended:* public and optional —
   each pinned value is an outcome Oak can produce, they make re-runs
   reproducible, and `createdBy` must exist anyway because froe has no session
   user (default `admin`).
3. **Password carriage.** *Recommended:* accept both `password` (plaintext,
   hashed offline with a fresh CSPRNG salt) and `passwordHash` (restricted to
   the configured shape), and document that plaintext in a batch file is a
   secret at rest.
4. **Non-throwing failures** (already a member, invalid impersonator, absent
   property). *Recommended:* exact Oak behaviour — no write, reported in the
   output, batch not failed — with the extended `test` op (§9) for callers who
   need a hard precondition. `add-members` mirrors `addMembers(String…)`, so
   besteffort's missing existence and cycle checks apply; no separate
   `addMember(Authorizable)` form.
5. **Hash-order corner cases.** *Decided (plan 0012):* reproduced — the
   tree-bin link order and the session's child order are deterministic
   (§3.2); the former refusals R-um-hash-order and R-um-member-tiebreak
   are withdrawn.
6. **Session protection outside user content.** froe's generic `set` and
   `remove-property` do not apply the session layer's protected-item rule
   anywhere (§6.2); this document requires it below authorizables.
   *Recommended:* apply it repository-wide in the same change (`jcr:created`
   on a `mix:created` node in `/content` is just as protected), with its own
   interop refusal cases.
