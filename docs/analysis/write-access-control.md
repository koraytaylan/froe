# Access control content and the permission store: what a JCR access-control edit writes

Behaviour-exact specification of what Oak writes when access control is
edited, under the Sling launcher the interoperability suite runs: the policy
content an `AccessControlManager` call sequence leaves in the session, the
checks the commit runs on it, and the permission-store entries the
`PermissionHook` derives from it in the same commit — including for a move,
copy or removal of a subtree that merely contains a policy. It replaces the
blanket refusal **R-access-control** of
[`write-content-edits.md`](write-content-edits.md) §3.7.3 (cited below as
**WCE §n**) with reproduction everywhere Oak accepts and acts, and with named
refusals exactly where Oak refuses or where its result depends on an order
this document cannot pin.

Builds on (does not repeat): WCE §1 (the hook chain and its order), §2 (edit
shapes as diffs), §4 (property-family index maintenance), §5.4 (`:childOrder`),
§5.5 (move), §5.6 (`Workspace.copy`), §5.7 (mixins); and
[`index-property-storage.md`](index-property-storage.md) (**IPS**).

## Sources and revisions

Oak Java is cited as `<module>` and a path below
`src/main/java/org/apache/jackrabbit/oak/`; Oak resources below
`src/main/resources/org/apache/jackrabbit/oak/`. The revision read is the
pinned commit `4984c4cf26a7ca58ae9ce12c63190b7f492bda78`; the consumer build is
Oak **1.90.0** (tag `jackrabbit-oak-1.90.0`, commit
`995c2628c9954e1b2232ac65616471111b336ce4`).

Every source file cited here was diffed against the tag
(`git diff 4984c4cf26 jackrabbit-oak-1.90.0 -- …`) over these trees:
`oak-core` `security/authorization/**`, `security/privilege/**`,
`security/internal/**`, `security/user/UserValidator.java`,
`security/user/UserInitializer.java`, `plugins/nodetype/**`, `plugins/tree/**`,
`core/**`, `plugins/index/IndexUtils.java`, `InitialContent.java`, the resource
`builtin_nodetypes.cnd`; all of `oak-security-spi`; all of
`oak-authorization-principalbased`; `oak-store-spi` `spi/commit/**` and
`plugins/memory/MemoryNodeBuilder.java`; `oak-jcr` `jcr/session/**` and
`jcr/delegate/{NodeDelegate,SessionDelegate,WorkspaceDelegate,AccessControlManagerDelegator}.java`;
`oak-api` `api/CommitFailedException.java`. **The only differences are the
`pom.xml` version lines of `oak-security-spi` and
`oak-authorization-principalbased`; no behaviour specified here differs
between the pinned commit and 1.90.0.**

The Sling side was read from the pinned image
(`crates/froe-cli/tests/interop/environment.rs`): the feature
`org.apache.sling.starter-14-oak_tar.slingosgifeature` (configurations quoted
in §1), the `OSGI-INF` descriptors of every jar in the image, the jar
`jackrabbit-jcr-commons-2.22.3.jar` (for `Text.escapeIllegalJcrChars`, read
with `javap -c`), and `org.apache.sling.jcr.oak.server` 1.4.4 at its tag
(`internal/OakSlingRepositoryManager.java`,
`internal/OakSlingRepositoryManagerConfiguration.java`).

---

## 1. Which authorization configurations are active

### 1.1 The composite

`SecurityProviderRegistration` (`oak-core`
`security/internal/SecurityProviderRegistration.java`) binds every
`AuthorizationConfiguration` service into one
`CompositeAuthorizationConfiguration`, and registers the security provider
only once every pid in `requiredServicePids` is bound. The feature configures
`org.apache.jackrabbit.oak.security.internal.SecurityProviderRegistration`
with the six defaults **plus**
`org.apache.jackrabbit.oak.spi.security.authorization.principalbased.impl.PrincipalBasedAuthorizationConfiguration`.
A scan of every jar's `OSGI-INF/*.xml` for
`<provide interface="org.apache.jackrabbit.oak.spi.security.authorization.AuthorizationConfiguration"`
finds exactly two providers: `oak-core` and
`oak-authorization-principalbased`. `oak-authorization-cug` is not in the
feature. So the composite holds exactly:

| Configuration | Ranking | Feature configuration | Source of ranking |
| --- | --- | --- | --- |
| `PrincipalBasedAuthorizationConfiguration` | **500** | `enableAggregationFilter = true` | `oak-authorization-principalbased` `spi/security/authorization/principalbased/impl/PrincipalBasedAuthorizationConfiguration.java`, `configurationRanking() default 500` |
| `AuthorizationConfigurationImpl` (default, ACL-based) | **100** | `importBehavior = "besteffort"` | `oak-core` `security/authorization/AuthorizationConfigurationImpl.java`, `configurationRanking() default 100` |

`CompositeConfiguration.addConfiguration` (`oak-security-spi`
`spi/security/CompositeConfiguration.java`) keeps configurations in descending
ranking, so the principal-based configuration is first.
`authorizationCompositionType` is not configured: `AND` (read-side only).

`FilterProviderImpl` is configured with `path = "/home/users/system/sling"`:
the principal-based model handles only system-user principals whose node is
at or below that path (§4).

Other parameters that matter here, all defaults: `administrativePrincipals`
empty, `readPaths` = `/jcr:system/rep:namespaces`, `/jcr:system/jcr:nodeTypes`,
`/jcr:system/rep:privileges` (read-side only), `permissionsJr2` unset.

### 1.2 One restriction provider for both

`createSecurityProvider` passes
`authorizationParams = {restrictionProvider: WhiteboardRestrictionProvider}`
to the builder, and `ConfigurationInitializer.initializeConfigurations`
(`oak-core` `security/internal/ConfigurationInitializer.java`) merges it into
**each** child configuration's parameters. Both
`AuthorizationConfigurationImpl.getRestrictionProvider` and
`PrincipalBasedAuthorizationConfiguration.getRestrictionProvider` read that
parameter, so both return the same instance, and
`CompositeAuthorizationConfiguration.getRestrictionProvider` (a
`LinkedHashSet` of the two) collapses to that single
`WhiteboardRestrictionProvider` (`CompositeRestrictionProvider.newInstance`
with one element returns it).

The only `RestrictionProvider` service in the image is `oak-core`
`security/authorization/restriction/RestrictionProviderImpl` (scan of every
jar's `<provide interface=…RestrictionProvider"`; `org.apache.sling.jcr.jackrabbit.accessmanager`
only references the interface). **Every restriction read, written or
validated below is `RestrictionProviderImpl`'s**, with no composite set
(`AbstractRestrictionProvider.isSupportedByAnotherProvider` answers false).

### 1.3 Workspace and mounts

The default workspace is `"default"`
(`OakSlingRepositoryManagerConfiguration.defaultWorkspace() default "default"`,
not overridden in the feature). No `MountInfoConfig` is configured, so
`MountPermissionProvider.getPermissionRootName(defaultMount, "default")` is
`"default"`: the permission root is **`/jcr:system/rep:permissionStore/default`**
(`oak-core` `security/authorization/permission/MountPermissionProvider.java`).
`AuthorizationInitializer` (`oak-core`
`security/authorization/AuthorizationInitializer.java`) created it, typed
`rep:PermissionStore`, together with `/jcr:system/rep:permissionStore` and the
property index `/oak:index/acPrincipalName` (§6).

### 1.4 What the commit chain contributes

From WCE §1.5–§1.6, restricted to authorization:

| Step | Component | Effect on access control |
| --- | --- | --- |
| 8 (validators) | `PermissionStoreValidatorProvider` | fails any session change under `/jcr:system/rep:permissionStore` (`Constraint 41`) |
| 8 | `PermissionValidatorProvider` | permission checks; not applicable to the administrative session (WCE §3.8) |
| 8 | `AccessControlValidatorProvider` | §2.7 |
| 8 | `PrincipalPolicyValidatorProvider` | §4.4 |
| 8 | `UserValidatorProvider` | passes for every shape below (§4.5) |
| 9 (post-validation) | `PermissionHook` | §3 |
| 9 | `JcrAllCommitHook` | inert: acts only on children **added** under `/jcr:system/rep:privileges` (`oak-core` `security/privilege/JcrAllCommitHook.java`, `PrivilegeDiff.childNodeAdded`) |
| 7 | `VersionablePathHook` | inert for policy content (acts only on `jcr:versionHistory`) |

`PrincipalBasedAuthorizationConfiguration.getCommitHooks` returns
`emptyList()`: the principal-based model has **no** permission store.

---

## 2. Node-based policies: the content model and the API that writes it

### 2.1 Node types

From `oak-core` resource `builtin_nodetypes.cnd`:

```
[rep:AccessControllable]  mixin
  + rep:policy (rep:Policy) protected IGNORE
[rep:RepoAccessControllable]  mixin
  + rep:repoPolicy (rep:Policy) protected IGNORE
[rep:Policy]  abstract
[rep:ACL] > rep:Policy  orderable
  + * (rep:ACE) = rep:GrantACE protected IGNORE
[rep:ACE]
  - rep:principalName (STRING) protected mandatory IGNORE
  - rep:privileges (NAME) protected mandatory multiple IGNORE
  - rep:nodePath (PATH) protected IGNORE      /* deprecated */
  - rep:glob (STRING) protected IGNORE        /* deprecated */
  - * (UNDEFINED) protected IGNORE            /* deprecated */
  + rep:restrictions (rep:Restrictions) = rep:Restrictions protected IGNORE
[rep:GrantACE] > rep:ACE
[rep:DenyACE] > rep:ACE
[rep:Restrictions]
  - * (UNDEFINED) protected IGNORE
  - * (UNDEFINED) protected multiple IGNORE
```

Names (`oak-security-spi`
`spi/security/authorization/accesscontrol/AccessControlConstants.java`):
`REP_POLICY = "rep:policy"`, `REP_REPO_POLICY = "rep:repoPolicy"`,
`REP_PRINCIPAL_NAME`, `REP_PRIVILEGES`, `REP_RESTRICTIONS = "rep:restrictions"`,
`AC_NODETYPE_NAMES = {rep:Policy, rep:ACL, rep:ACE, rep:DenyACE, rep:GrantACE, rep:Restrictions}`.

A policy is addressed by an **Oak path or `null`**: `null` is the repository
level, stored on the root as mixin `rep:RepoAccessControllable` and child
`rep:repoPolicy`; any path (including `/`) is node level, stored as mixin
`rep:AccessControllable` and child `rep:policy`
(`oak-core` `security/authorization/accesscontrol/Util.java`, `getMixinName`,
`getAclName`).

### 2.2 How a session reaches the manager

`SessionContext.getAccessControlManager` (`oak-jcr`
`jcr/session/SessionContext.java`) asks the composite configuration on the
session's own `MutableRoot` (so the manager sees and edits transient state)
and wraps it in `JackrabbitAccessControlManagerDelegator`, whose `setPolicy`
and `removePolicy` run as write `SessionOperation`s
(`jcr/delegate/AccessControlManagerDelegator.java`). With two configurations,
`CompositeAuthorizationConfiguration.getAccessControlManager` returns a
`CompositeAccessControlManager` (`oak-core`
`security/authorization/composite/CompositeAccessControlManager.java`) over
`[PrincipalBasedAccessControlManager, AccessControlManagerImpl]`:

* `getPolicies(absPath)` / `getApplicablePolicies(absPath)` concatenate both;
  the principal-based manager answers empty for every path
  (`PrincipalBasedAccessControlManager.getPolicies(String)` and
  `getApplicablePolicies(String)` log and return nothing), so path-based
  editing reaches only `AccessControlManagerImpl`.
* `setPolicy`/`removePolicy` call the first `PolicyOwner` whose
  `defines(absPath, policy)` is true; `AccessControlManagerImpl.defines` is
  `Util.isValidPolicy`: the policy is an `ACL` whose path equals the call's.

Everything in §2.3–§2.6 is `oak-core`
`security/authorization/accesscontrol/AccessControlManagerImpl.java`,
`ACL.java`, `Util.java`, and `oak-security-spi`
`spi/security/authorization/accesscontrol/{ACE,AbstractAccessControlManager}.java`.

### 2.3 Reading a policy (what the ACL object holds)

`AbstractAccessControlManager.getTree(oakPath, permission, checkAcContent=true)`
— used by every read and write below — throws `PathNotFoundException` if the
node does not exist and `AccessControlException("Tree … defines access control
content.")` if the composite context defines the node: its primary type is one
of `AC_NODETYPE_NAMES`, `rep:Permissions`, `rep:PermissionStore`
(`oak-core` `security/authorization/AuthorizationContext.java`), or it is named
`rep:principalPolicy`/`rep:restrictions` or typed `rep:PrincipalPolicy`,
`rep:PrincipalEntry`, `rep:Restrictions` (`oak-authorization-principalbased`
`…/impl/ContextImpl.java`).

`getPolicies(path)` → `createACL(path, tree, false)`: `null` unless the node is
of the mixin type (`ntMgr.isNodeType`, so a supertype counts) **and** has the
ACL child; otherwise a `NodeACL` whose entries are, for each child of the ACL
node **in `getChildren()` order** (`:childOrder`, then unlisted children in
builder order — `oak-core` `plugins/tree/impl/AbstractTree.getChildNames`):

* skipped unless it is of type `rep:ACE` (`Util.isACE`);
* skipped (with a warning) unless `restrictionProvider.validateRestrictions(path, ace)`
  succeeds (§2.6);
* otherwise an `Entry`: principal = name from `rep:principalName` (resolved
  through the principal manager, else a `PrincipalImpl` of that name — only the
  name ever matters below); `isAllow` = primary type is exactly
  `rep:GrantACE`; privilege bits =
  `PrivilegeBitsProvider.getBits(rep:privileges names)` — the **non-validating**
  form, which **silently drops unknown names**; restrictions =
  `readRestrictions(path, ace)` (§2.6).

`getApplicablePolicies(path)` returns a new empty `NodeACL` iff the node has no
ACL child under its mixin, **no child named like the ACL** without the mixin
("Colliding policy child", logged, nothing returned), and the node is of the
mixin type or `getEffectiveNodeType().supportsMixin(mixin)` — which is true for
any existing non-abstract mixin (`oak-core`
`plugins/nodetype/EffectiveNodeTypeImpl.supportsMixin`), i.e. always here.

### 2.4 Editing the ACL object

`ACL.addEntry(principal, privileges, isAllow, restrictions, mvRestrictions)`:

1. `privileges` empty → `AccessControlException`; each name must resolve
   through the privilege manager (unknown → `AccessControlException`) and must
   not be abstract.
2. `checkValidPrincipal` (`NodeACL`): the name must be non-empty. With
   `importBehavior = besteffort` (§1.1) `Util.checkValidPrincipal` accepts any
   principal, existing or not; an administrative principal only logs a warning.
   **No principal lookup affects content.**
3. Restrictions: mandatory definitions must be present (none are, §2.6); each
   map entry becomes `createRestriction(path, oakName, value(s))` (§2.6).
4. `entry = new Entry(principal, bits, isAllow, restrictions)`; **if
   `entries.contains(entry)` the call returns false and changes nothing.**
   `ACE.equals` compares principal **name**, `isAllow`, privilege bits and the
   restriction set (`RestrictionImpl.equals`: definition and `PropertyState`).
5. Otherwise `internalAddEntry(entry)` — the **merge**:
   * `subList` = existing entries, in list order, with the same principal name
     and an equal restriction set.
   * For each `existing` in `subList`:
     * same `isAllow`: if `existing` bits include the new bits → **return false**
       immediately (any complementary adjustments already made in this loop
       stay made); else replace `existing` **in place** by an entry with the
       union of bits, and remember not to append.
     * opposite `isAllow`: `updated = existing − new`; empty → remove
       `existing`; else if `updated` differs from `existing` (`!updated.includes(existingBits)`)
       → replace `existing` in place by `updated`; else leave it.
   * If no same-`isAllow` entry absorbed it, **append** the new entry.

`removeAccessControlEntry(ace)` removes the first equal entry, else
`AccessControlException("Cannot remove AccessControlEntry …")`.

`orderBefore(src, dest)`: `src.equals(dest)` → no-op; `index = dest == null ?
size − 1 : indexOf(dest)` (dest absent → exception); remove `src` (absent →
exception) and insert it at `index`. With `dest == null` the entry moves to the
end; with a `dest` after `src` it lands **before** `dest` because the removal
shifted `dest` left.

### 2.5 Writing: `setPolicy` and `removePolicy`

`setPolicy(path, acl)` → `Util.checkValidPolicy` (path must equal the ACL's)
→ `getTree(path, MODIFY_ACCESS_CONTROL, true)` → `setNodeBasedAcl`:

1. **ACL node.** If the node is of the mixin type and has the ACL child, every
   child of the ACL node is removed (`aceTree.remove()` for each child —
   including non-ACE children and ACEs the read in §2.3 skipped). Otherwise
   `createAclTree`:
   * unless the node is already of the mixin type, append the mixin to
     `jcr:mixinTypes` **as a raw property write** — `NAMES = [mixin]` when the
     property is absent, else the existing values followed by the mixin
     (`PropertyBuilder.copy(Type.NAME, mixins).addValue`). No
     `TreeUtil.addMixin`, so no autocreation and no redundancy check;
   * `TreeUtil.addChild(node, aclName, "rep:ACL")` (`oak-security-spi`
     `plugins/tree/TreeUtil.java`, the three-argument form): adds the child and
     sets `jcr:primaryType = rep:ACL` (`NAME`), nothing else. If the
     access-controlled node has `:childOrder`, the ACL name is appended to it
     (WCE §5.4, "Add").
2. `aclTree.setOrderableChildren(true)` → `:childOrder` = the ACL node's
   current child names, which is `[]` in both branches.
3. For each entry `i = 0, 1, …` of `acl.getEntries()` in list order:
   * name = `Util.generateAceName(ace, i)`: `"allow"` / `"deny"` for `i = 0`,
     else `"allow" + i` / `"deny" + i` — `i` is the position in the **whole**
     list, so `[allow P1, deny P2, allow P3]` gives `allow`, `deny1`, `allow2`;
   * `TreeUtil.addChild(aclTree, name, isAllow ? "rep:GrantACE" : "rep:DenyACE")`
     (appended to `:childOrder`);
   * `rep:principalName` = principal name, `STRING`;
   * `rep:privileges` = `getPrivilegeBitsProvider().getPrivilegeNames(bits)`
     as `NAMES`, **in that set's iteration order** (§2.5.1);
   * `restrictionProvider.writeRestrictions(path, ace, restrictions)`: if the
     set is non-empty, `TreeUtil.getOrAddChild(ace, "rep:restrictions",
     "rep:Restrictions")` and one property per restriction, its stored
     `PropertyState` verbatim (name, type, arity). Property order is
     immaterial (the digest sorts properties).

Consequences froe must reproduce:

* **Every `setPolicy` rewrites every entry**, not just the changed one. An
  untouched entry is re-emitted from its read form (§2.3): unknown privilege
  names dropped, `rep:privileges` re-derived and re-ordered (§2.5.1),
  deprecated restriction properties on the ACE node moved into a
  `rep:restrictions` child, other ACE properties and children dropped, entries
  with invalid restrictions and non-ACE children dropped, ACE names
  regenerated by position. When the result equals the stored content node for
  node, the commit diff shows no change; otherwise it does.
* An empty ACL is legal: `rep:policy` with `:childOrder = []` and no children.

`removePolicy(path, acl)` → the ACL node is removed (`aclTree.remove()`,
updating the parent's `:childOrder`); **the mixin stays**. No ACL →
`AccessControlException("No policy to remove at …")`.

#### 2.5.1 `rep:privileges` names and their order

`PrivilegeBitsProvider.getPrivilegeNames(bits)` (`oak-security-spi`
`spi/security/privilege/PrivilegeBitsProvider.java`), with the manager's
per-session provider over the session root:

1. If the bits equal the bits of **one** privilege definition under
   `/jcr:system/rep:privileges` (built-in or custom, aggregate or not, `jcr:all`
   included) → that single name. (The cache is filled with every child's
   `PrivilegeBits.getInstance(child)` → singleton; should two definitions share
   bits, the later one in child enumeration wins.)
2. Otherwise `collectPrivilegeNames`: a fresh `java.util.HashSet<String>`;
   for each child of `/jcr:system/rep:privileges` **in `getChildren()` order**
   whose bits are included in `bits`, add its name, and if it has
   `rep:aggregates`, add its declared aggregate names to a second set; then
   `removeAll(second set)`. The result is the maximal aggregates. The order
   written is that `HashSet`'s iteration order (the cached `LinkedHashSet`
   copy preserves it).

Java's `HashSet` iteration order, which froe must reproduce: table size starts
at 16 and doubles when an insertion makes the size exceed `0.75 × size` (13th
element → 32, 25th → 64); a name lands in bucket `(h ^ (h >>> 16)) & (n − 1)`
with `h = String.hashCode()` (UTF-16, 32-bit wrapping); iteration is by
ascending bucket, and within a bucket by **insertion order** (resizing splits
buckets preserving relative order; `removeAll` never shrinks the table).
Treeification needs eight names in one bucket of a 64-bucket table and does
not arise. Insertion order — the child enumeration order of
`/jcr:system/rep:privileges` (no `:childOrder`: `rep:Privileges` is not
orderable, so it is the segment child-map enumeration order) — matters only
for names sharing a bucket.

Bucket indexes of the built-in names (computed with the JDK's own
`String.hashCode` and the spreading above; reproducible with a few lines of
Java):

| Name | 16 | 32 | 64 | | Name | 16 | 32 | 64 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `jcr:read` | 3 | 3 | 35 | | `jcr:removeChildNodes` | 10 | 26 | 58 |
| `jcr:write` | 2 | 18 | 18 | | `jcr:nodeTypeManagement` | 3 | 3 | 3 |
| `rep:write` | 7 | 7 | 7 | | `rep:readNodes` | 15 | 15 | 15 |
| `jcr:all` | 6 | 6 | 38 | | `rep:readProperties` | 10 | 26 | 26 |
| `jcr:readAccessControl` | 5 | 5 | 5 | | `rep:addProperties` | 9 | 25 | 57 |
| `jcr:modifyAccessControl` | 5 | 5 | 37 | | `rep:alterProperties` | 7 | 7 | 39 |
| `jcr:versionManagement` | 3 | 3 | 3 | | `rep:removeProperties` | 13 | 13 | 13 |
| `jcr:lockManagement` | 9 | 25 | 57 | | `jcr:lifecycleManagement` | 5 | 5 | 37 |
| `jcr:modifyProperties` | 6 | 22 | 54 | | `jcr:retentionManagement` | 3 | 19 | 51 |
| `jcr:addChildNodes` | 12 | 12 | 44 | | `jcr:workspaceManagement` | 10 | 26 | 26 |
| `jcr:removeNode` | 2 | 2 | 2 | | `jcr:nodeTypeDefinitionManagement` | 6 | 6 | 6 |
| `jcr:namespaceManagement` | 4 | 4 | 4 | | `rep:privilegeManagement` | 1 | 1 | 33 |
| `rep:userManagement` | 10 | 26 | 26 | | `rep:indexDefinitionManagement` | 5 | 5 | 5 |

Worked examples: `jcr:read` + `jcr:write` inserts 11 names (16 buckets) and
writes `[jcr:write, jcr:read]`; `jcr:addChildNodes` + `jcr:removeNode` writes
`[jcr:removeNode, jcr:addChildNodes]`; `jcr:read` + `jcr:versionManagement`
share bucket 3, so their order is the privilege-tree enumeration order.

#### 2.5.2 Privilege bits

`PrivilegeBits` (`oak-security-spi` `spi/security/privilege/PrivilegeBits.java`):
built-in names map to fixed bits regardless of content — `rep:readNodes` 1,
`rep:readProperties` 2, `rep:addProperties` 4, `rep:alterProperties` 8,
`rep:removeProperties` 16, `jcr:addChildNodes` 32, `jcr:removeChildNodes` 64,
`jcr:removeNode` 128, `jcr:readAccessControl` 256, `jcr:modifyAccessControl`
512, `jcr:nodeTypeManagement` 1024, `jcr:versionManagement` 2048,
`jcr:lockManagement` 4096, `jcr:lifecycleManagement` 8192,
`jcr:retentionManagement` 16384, `jcr:workspaceManagement` 32768,
`jcr:nodeTypeDefinitionManagement` 65536, `jcr:namespaceManagement` 131072,
`rep:privilegeManagement` 262144, `rep:userManagement` 524288,
`rep:indexDefinitionManagement` 1048576; aggregates `jcr:read` 3,
`jcr:modifyProperties` 28, `jcr:write` 252, `rep:write` 1276.
`getInstance(tree)` uses those for built-in names and otherwise the node's
`rep:bits` (`LONGS`); `jcr:all` is **not** built-in and is read from
`/jcr:system/rep:privileges/jcr:all/rep:bits`, which `JcrAllCommitHook`
maintains as the union of every non-aggregate privilege. `rep:next` (on
`rep:privileges`) is read only when registering a privilege
(`oak-core` `security/privilege/PrivilegeDefinitionWriter.java`) and is never
touched by access-control edits. Bits compare by value
(`UnmodifiableData.equals`); a single long while the bits fit, an array
beyond.

### 2.6 Restrictions

`RestrictionProviderImpl` (`oak-core`
`security/authorization/restriction/RestrictionProviderImpl.java`) supports,
none mandatory:

| Name | Required type | Stored as |
| --- | --- | --- |
| `rep:glob` | `STRING` | single `STRING` |
| `rep:ntNames` | `NAMES` | multi `NAME` |
| `rep:prefixes` | `STRINGS` | multi `STRING` |
| `rep:itemNames` | `NAMES` | multi `NAME` |
| `rep:current` | `STRINGS` | multi `STRING` |
| `rep:globs` | `STRINGS` | multi `STRING` |
| `rep:subtrees` | `STRINGS` | multi `STRING` |

`AbstractRestrictionProvider` (`oak-security-spi`
`spi/security/authorization/restriction/AbstractRestrictionProvider.java`):

* **Repository level (`path == null`) supports no restriction**:
  `getSupportedRestrictions(null)` is empty, `createRestriction(null, …)`
  throws `AccessControlException("Unsupported restriction at null")`,
  `readRestrictions(null, …)` is empty.
* `createRestriction(path, name, Value)` — the `restrictions` map: unknown
  name → exception; the value's JCR type must equal the definition's base type
  tag; an array definition yields a **one-value multi** property. 
  `createRestriction(path, name, Value...)` — the `mvRestrictions` map: every
  value's type must match; a non-array definition requires exactly one value
  and yields a **single** property. So the stored arity is the definition's,
  whichever map the caller used.
* `readRestrictions(path, ace)`: the properties of the `rep:restrictions`
  child, or of the ACE itself when that child is absent (backwards
  compatibility), excluding `rep:principalName`, `rep:privileges` and every
  `jcr:`-prefixed name; a supported name whose stored type differs from the
  definition is ignored.
* `validateRestrictions(path, ace)` (also `RestrictionProviderImpl`): at
  repository level any restriction property → exception; otherwise an
  unsupported name or a type other than the definition's → exception; and
  `rep:glob` and each `rep:globs` value may contain at most **20** `*`
  (`GlobPattern.validate`, `MAX_WILDCARD = 20`).

### 2.7 `AccessControlValidator`: what the commit refuses

`oak-core` `security/authorization/accesscontrol/AccessControlValidator.java`,
built per commit by `AccessControlValidatorProvider` with a privilege manager
and bits provider over the **before** root. It descends (through
`VisibleValidator`, hidden items skipped) into every added or changed node,
**including every node of an added subtree** (move destination, copy), and
not into deleted ones. All failures are
`CommitFailedException("AccessControl", code, …)`, rendered
`OakAccessControl00nn`.

| Code | When |
| --- | --- |
| 1 | `restrictionProvider.validateRestrictions` fails for an ACE (on the ACE when it or any of its properties is added/changed, and on a changed/added `rep:Restrictions` child of an ACE) — §2.6 |
| 2 | an added/changed `rep:Restrictions` node whose parent is not an ACE and not access-control content by the composite context |
| 3 | a `rep:ACL` node named other than `rep:policy`, or than `rep:policy`/`rep:repoPolicy` on the root |
| 4 | an added/changed `rep:ACL` node without `:childOrder` ("Order of children is not stable") |
| 5 | an ACL whose parent's primary type is in `AC_NODETYPE_NAMES` |
| 6 | an ACL whose parent lacks the required mixin (`rep:AccessControllable` for `rep:policy`, `rep:RepoAccessControllable` for `rep:repoPolicy`; `TypePredicate`, so subtypes count) |
| 7 | an ACE (`rep:GrantACE`/`rep:DenyACE` exactly) whose parent is not `rep:ACL` |
| 8 | an ACE whose `rep:principalName` is missing or empty |
| 9 | an ACE with no `rep:privileges` values |
| 10 | an ACE naming a privilege unknown to the before root |
| 11 | an ACE naming an abstract privilege |
| 12 | `rep:RepoAccessControllable` in `jcr:mixinTypes` (added/changed) of a non-root node; a `rep:repoPolicy` on a non-root node |
| 13 | two ACEs of one added/changed ACL equal as `ValidationEntry` (principal name, `isAllow`, bits, restriction set) — "Duplicate ACE" |

Codes 3–6 and 13 are checked when the ACL node itself is added or changed;
7–11 when an ACE node is added/changed or one of its properties is. Note that
`checkValidPolicy` runs for a **moved or copied** ACL too: a legacy ACL lacking
`:childOrder`, holding duplicate entries, or naming a since-unregistered
privilege makes Oak refuse moving or copying the subtree that contains it.

---

## 3. The permission store: `PermissionHook`

`oak-core` `security/authorization/permission/PermissionHook.java` and
`PermissionStoreEditor.java`. It is a `PostValidationHook`: it runs after every
validator and **after `IndexUpdate`**, and nothing after it validates or
indexes its output (WCE §1.2, §1.6).

### 3.1 The diff

`processCommit(before, after)`: `rootAfter = after.builder()`;
`permissionStore = rootAfter/jcr:system/rep:permissionStore`; a
`PrivilegeBitsProvider` over a read-only root of `after`; `TypePredicate`s
`isACL` (`rep:ACL`), `isACE` (`rep:ACE`, so both subtypes), `isGrantACE`
(`rep:GrantACE`), all over `after`'s type registry. Then
`after.compareAgainstBaseState(before, new Diff(""))`, each node's path being
`parentPath + '/' + name` (so the root's children have paths `/x`, and the
diff's `parentPath` for a root child is `""`):

| Callback | Hidden name | Node is ACL | Otherwise |
| --- | --- | --- | --- |
| `childNodeAdded(name, after)` | ignored | `modified.put(e.path, editor(after))` | recurse into the whole added subtree |
| `childNodeDeleted(name, before)` | ignored | `deleted.put(e.path, editor(before))` | recurse into the whole deleted subtree |
| `childNodeChanged`, ACL before **and** after | ignored | `modified.put(e.path, editor(after))`; `b = editor(before)`; `b.removePermissionEntries(other = editorAfter)` drops from `b` every principal present in the after editor; if `b` is non-empty, **`deleted.put(parentPath, b)`** | — |
| `childNodeChanged`, ACL before only | ignored | `deleted.put(e.path, editor(before))` | — |
| `childNodeChanged`, ACL after only | ignored | `modified.put(e.path, editor(after))` | — |
| `childNodeChanged`, neither | ignored | — | recurse |

The diff never descends **into** an ACL node: an ACL is handled as a unit.
`modified` and `deleted` are `HashMap<String, PermissionStoreEditor>`; `apply()`
then runs `removePermissionEntries()` for every `deleted` value, then
`updatePermissionEntries()` for every `modified` value, each in `HashMap`
iteration order.

**Key quirk.** The changed-both case keys `deleted` by `parentPath`, the other
cases by the editor's path (§3.2). They coincide except at the root, where
three puts share key `""`: a changed `/rep:policy` whose before-editor still
holds a principal (one the new ACL lost), a changed `/rep:repoPolicy` likewise,
and a deleted `/rep:repoPolicy` (put even when empty). When two of them happen
in one commit, **the later `put` (in diff visiting order) overwrites the
earlier** and the overwritten editor's removals never happen, leaving stale
entries. A deleted `/rep:policy` uses key `"/"` and an added or changed one
reaches `modified` under `"/"`, so neither collides.

The visiting order is Oak's and deterministic. `PermissionHook` diffs two
`SegmentNodeState`s (each hook's result is a written segment state), so a node
with many children reports them as `MapRecord.compare` does: a merged walk of
both maps in (unsigned map hash, then `String.compareTo`) order, deletions,
changes and additions interleaved; two branches compare bucket by bucket; a
diff record's own entry is reported after the rest of its base. At the root,
`rep:policy` comes before `rep:repoPolicy`, so **the repository policy's
removal survives** and the root policy's lost principals keep their entries
(image-verified; `content::map::compare`, `access_control::diff`).

### 3.2 The editor

`new PermissionStoreEditor(parentPath, name, node, permissionRoot, …)`:

* `accessControlledPath` = `""` if `name` is `rep:repoPolicy`; else
  `parentPath`, or `"/"` when `parentPath` is empty (the root's `rep:policy`).
* `nodeName = String.valueOf(accessControlledPath.hashCode())`
  (`PermissionUtil.getEntryName`) — Java `String.hashCode` over UTF-16, 32-bit
  wrapping, decimal with a leading `-` when negative. `""` → `"0"`, `"/"` →
  `"47"`, `/content/froe-edits/acl` → `"-1955441666"`.
* `permissionRoot` = `permissionStore/<getPermissionRootName(mount, workspace)>`
  = `…/rep:permissionStore/default` (§1.3).
* Entries: `orderedChildNames` = the ACL node's `:childOrder` values (as a
  `LinkedHashSet`), plus, if the node has more children than that list has
  names, every child name in `getChildNodeNames()` order appended (names already
  listed keep their place). Then `index = 0`; for each name whose child is of
  type `rep:ACE` (others skipped **without** consuming an index):
  `isAllow = isGrantACE`; `bits = bitsProvider.getBits(rep:privileges names)`
  (non-validating); `restrictions = readRestrictions(emptyToNull(accessControlledPath), ace)`
  (§2.6; empty at repository level); principal key =
  `Text.escapeIllegalJcrChars(rep:principalName)`; append
  `AcEntry(index, isAllow, bits, restrictions)` to that principal's list;
  `index++`. So **`index` is the ACE's position among all ACEs of the ACL**,
  not per principal.

`Text.escapeIllegalJcrChars` (`jackrabbit-jcr-commons` 2.22.3
`org.apache.jackrabbit.util.Text`, read from the bytecode): each character that
is one of `% / : [ ] * | \t \r \n`, or is `.` in a name shorter than 3
characters, or is a space at the first or last position, becomes `%` followed
by two upper-case hex digits of the character (`ch / 16`, `ch % 16`); all
others are copied. `everyone` → `everyone`; `a:b/c` → `a%3Ab%2Fc`.

### 3.3 Layout

```
/jcr:system/rep:permissionStore            rep:PermissionStore
  /default                                 rep:PermissionStore
    /<escaped principal name>              rep:PermissionStore
        rep:numPermissions (LONG)          – see §3.5
      /<hash of accessControlledPath>      rep:PermissionStore
          rep:accessControlledPath (STRING)
        /<index>                           rep:Permissions
            rep:isAllow (BOOLEAN)
            rep:privileges (LONGS)          – §3.6
            <each restriction property, verbatim>
        /c<k>                              rep:PermissionStore   – collision, §3.4
            rep:accessControlledPath (STRING)
          /<index>                         rep:Permissions …
```

Every `jcr:primaryType` is `NAME`. No node here has `:childOrder`.
`rep:modCount`, declared by `rep:PermissionStore` in `builtin_nodetypes.cnd`,
is **never written** (no writer in `oak-core` or `oak-security-spi`).

### 3.4 `updatePermissionEntries()` — for an added or changed ACL

For each principal key in the editor's `HashMap` (order immaterial: each
touches only its own principal node):

1. `principalRoot = permissionRoot.child(key)`; if it has no
   `jcr:primaryType`, set `rep:PermissionStore`.
2. `parent = principalRoot.child(nodeName)`; if no `jcr:primaryType`, set
   `rep:PermissionStore`.
3. If `parent` has `rep:accessControlledPath`:
   * equal to this path → keep `parent`;
   * different (**hash collision**) → scan `parent`'s children whose name
     starts with `c`: the one whose `rep:accessControlledPath` equals this
     path becomes `parent`; if none, `idx` = the number of `c`-children
     scanned, then try `"c" + idx`, `idx + 1`, … until a name that does not
     exist, create it typed `rep:PermissionStore`, and use it; in both cases
     set its `rep:accessControlledPath`. (The result does not depend on
     enumeration order.)

   Otherwise (new hash node) set `rep:accessControlledPath` = this path.
4. `updateEntries`: remove every child of `parent` whose name does **not**
   start with `c`; then for each `AcEntry` of this principal in list order,
   `parent.child(String.valueOf(index))` with `jcr:primaryType = rep:Permissions`,
   `rep:isAllow`, `rep:privileges` (§3.6), and each restriction's
   `PropertyState` copied verbatim (§2.6).
5. If `parent.isNew()` — it did not exist in `after`, the state handed to the
   hook (`MemoryNodeBuilder.isNew`: `exists() && !getBaseState().exists()`)
   — `updateNumEntries(+1)`.

### 3.5 `removePermissionEntries()` — for a deleted ACL, or the principals a changed ACL lost

For each principal key:

1. No principal node → error logged, nothing written.
2. `parent = principalRoot/nodeName`; absent → next principal.
3. `parent`'s `rep:accessControlledPath` equals this path:
   * if it has `c`-children: the **first** `c`-child in
     `parent.getChildNodeNames()` order becomes the new hash node (a stored
     hash node enumerates its map in hash order, without the children this
     hook already removed; a hash node this hook promoted enumerates its
     base's children, then the re-attached ones in the `HashMap` order of
     `ModifiedNodeState`'s child map) —
     every other `c`-child is copied under it with its own name, and
     `principalRoot.setChildNode(nodeName, thatChild.getNodeState())` replaces
     `parent` (so the promoted node keeps its `rep:accessControlledPath`, its
     entries and its type, now named `nodeName`); `removed = true`;
   * else `removed = parent.remove()`.
4. Otherwise remove every `c`-child whose path equals this path
   (`removed = child.remove()`).
5. If `removed`, `updateNumEntries(−1)`.

`updateNumEntries(cnt)` on the principal node: if it lacks
`rep:numPermissions` **and is not new** → nothing (a legacy principal node
without a counter stays without one); else `n = (absent ? 0 : value) + cnt`;
`n < 0` → **remove** `rep:numPermissions` (error logged); else set it, `LONG`.
A principal node is never removed, even when it loses its last entry.

### 3.6 `rep:privileges` in the store

`JcrAllUtil.asPropertyState("rep:privileges", bits, provider)`
(`oak-security-spi` `spi/security/privilege/JcrAllUtil.java`): if the bits are
not a built-in value (`isBuiltin`: a single long present in `BUILT_IN_BITS`)
and include the bits of `jcr:all` (read from the after state, §2.5.2) →
`LONGS [-1]` (`DYNAMIC_JCR_ALL_VALUE`); else `bits.asPropertyState` → `LONGS`
of the bits' longs — **always multi-valued**, one value while the bits fit in
one long. Examples: `jcr:read` → `[3]`; `jcr:read`+`jcr:write` → `[255]`;
`jcr:all` → `[-1]`.

### 3.7 What each edit shape produces

Derived from §3.1–§3.5 with the diffs of WCE §2. "Write P" means
`updatePermissionEntries` for principals P; "remove P" means
`removePermissionEntries`.

| Edit | Permission-store effect |
| --- | --- |
| first policy on a node (setPolicy, `add-ace` on a node without one) | write all principals of the new ACL at its path; each new hash node `+1` |
| ACL changed in place | write every principal still present (entries rewritten from scratch, unchanged ones included); remove the principals no longer present |
| `setPolicy` producing node-for-node identical content | nothing (no diff) |
| `removePolicy`; `set-mixins` dropping the mixin (§5.1) | remove every principal of the old ACL |
| empty ACL added | nothing |
| `remove-node` of a subtree | remove, for **every** ACL in the subtree, its principals at its old path |
| `move`/`rename` of a subtree | remove at every old path, write at every new path (each its own hash node; `numPermissions` −1 then +1) |
| `Workspace.copy` of a subtree (its own commit, WCE §5.6) | write every copied ACL at its new path |
| reorder of the access-controlled node among its siblings | nothing (only the parent's `:childOrder` changes) |
| repository policy | as above at path `""`, hash node `"0"`, never with restrictions |
| ACL moved by `Session.move` of the `rep:policy` node itself (§5.1) | remove at the source node's path, write at the destination's |

The hook's own writes are **not indexed** (it runs after `IndexUpdate`), are
not seen by `PermissionStoreValidator` (it runs after the validators), and are
never subject to `TypeEditor` or `NameValidator`. This is why the
`rep:permissionStore` nodes of a Sling-written store are absent from
`/oak:index/nodetype` (IPS §13, the "nine `rep:PermissionStore` and
`rep:Permissions`" observation): **the hook placement, not initial content,
explains them**, and froe must not index its permission-store writes either.

---

## 4. Principal-based authorization

Active (§1.1) and handled only for system-user principals whose node is at or
below `/home/users/system/sling`. Sources: `oak-authorization-principalbased`
`spi/security/authorization/principalbased/impl/` —
`PrincipalBasedAccessControlManager.java`, `PrincipalPolicyImpl.java`,
`AbstractEntry.java`, `PrincipalPolicyValidatorProvider.java`,
`FilterProviderImpl.java`, `Constants.java`, and the resource
`…/principalbased/impl/nodetypes.cnd`.

### 4.1 Content model

```
[rep:PrincipalBasedMixin]  mixin
  + rep:principalPolicy (rep:PrincipalPolicy) protected IGNORE
[rep:PrincipalPolicy] > rep:Policy  orderable
  - rep:principalName (STRING) protected mandatory IGNORE
  + * (rep:PrincipalEntry) = rep:PrincipalEntry protected IGNORE
[rep:PrincipalEntry]
  - rep:effectivePath (PATH) protected mandatory IGNORE
  - rep:privileges (NAME) multiple protected mandatory multiple IGNORE
  + rep:restrictions (rep:Restrictions) = rep:Restrictions protected IGNORE
```

The policy lives **on the system user's own node** (a `rep:SystemUser`).
Entries are allow-only and carry the path they apply to; there is no
permission store and no commit hook.

### 4.2 Principal resolution

`FilterImpl.isValidPrincipal` accepts only a `SystemUserPrincipal` whose
item-based path is at or below the filter root; `getOakPath(principal)` is that
user node's path. With `importBehavior = besteffort` the manager does not
re-resolve the name (`canHandle`), so the caller's principal object is what is
judged: it must be the principal the principal manager returns for a system
user. froe's equivalent: the node whose `rep:principalName` equals the name,
whose primary type is `rep:SystemUser`, and whose path is at or below
`/home/users/system/sling` (found through the unique `/oak:index/principalName`
definition, `declaringNodeTypes = [rep:Authorizable]` — `oak-core`
`security/user/UserInitializer.java`). No such node → Oak offers no policy
(`getApplicablePolicies(principal)` and `getPolicies(principal)` return none):
refuse (**R-ac-principal**).

### 4.3 Editing and writing

`PrincipalPolicyImpl.addEntry(effectivePath, privileges, restrictions, mvRestrictions)`:
`effectivePath` is an absolute path or `null` (repository level; no existence
check); privileges as §2.4 step 1; restrictions created with
`createRestriction(effectivePath, …)` (so none at repository level); the new
`EntryImpl` is **appended unless an equal entry exists** — no merging
(`AbstractEntry.equals`: equal `effectivePath` plus `ACE.equals`).
`removeAccessControlEntry` removes an equal entry or throws. `orderBefore(src,
dest)`: `dest == null` → move to the end; else remove `src` and insert it at
the index `dest` had **before** the removal (unlike §2.4).
Reading (`createPolicy`) keeps entries whose restrictions validate, in
`getChildren()` order, privileges via the non-validating `getBits`.

*Correction (plan 0012):* an entry **without** a `rep:restrictions` child
has **no** restrictions — unlike §2.5's `readRestrictions`, the
principal-based module never falls back to properties on the entry itself.
`Utils.hasValidRestrictions` skips validation and keeps the entry when
`Utils.hasRestrictions(entry)` (a `rep:restrictions` child exists) is false,
and `Utils.readRestrictions` returns the empty set then, before asking the
provider (`oak-authorization-principalbased`
`PrincipalPolicyImpl`, `PrincipalBasedAccessControlManager`, `EntryCache`).
A `rep:glob` stored on such an entry is ignored, and rewriting the policy
drops it.

`setPolicy(userPath, policy)` (`defines`: the path is under the filter root
and equals the policy's):

1. If `rep:principalPolicy` exists, remove it.
2. `TreeUtil.addMixin(userNode, "rep:PrincipalBasedMixin", …)` — WCE §5.7
   semantics: no-op if already of that type, else appended to
   `jcr:mixinTypes`; the mixin autocreates nothing.
3. `TreeUtil.addChild(userNode, "rep:principalPolicy", "rep:PrincipalPolicy")`
   (three-argument form; `rep:Authorizable` is not orderable, so no parent
   `:childOrder`), `setOrderableChildren(true)` (`:childOrder = []`),
   `rep:principalName` = principal name (`STRING`).
4. For entry `i`: child `"entry" + i` of type `rep:PrincipalEntry`,
   `rep:effectivePath` = `effectivePath` or `""` (`PATH`), `rep:privileges` =
   `getPrivilegeNames(bits)` (`NAMES`, order §2.5.1),
   `writeRestrictions(userPath, entry, restrictions)` (§2.5).

`removePolicy`: remove `rep:principalPolicy` (mixin stays); none → exception.

### 4.4 `PolicyValidator` refusals

All `AccessControl` unless noted. The validator runs on the whole commit
(outside `/jcr:system/jcr:nodeTypes`):

| Code | When |
| --- | --- |
| 30 | a node typed `rep:PrincipalPolicy` (its `jcr:primaryType` added) not named `rep:principalPolicy` |
| 31 | `jcr:primaryType` changed from or to `rep:PrincipalPolicy` |
| 32 | an added/changed child named `rep:principalPolicy` not typed `rep:PrincipalPolicy` — **anywhere**, not only on users |
| 33 | `rep:principalPolicy` whose parent lacks `rep:PrincipalBasedMixin` |
| 34 | an added/changed node named `rep:restrictions` not typed `rep:Restrictions` — **anywhere** |
| 35 | invalid restrictions of a `rep:PrincipalEntry` (§2.6, against its effective path) |
| 2 | a `rep:restrictions` node whose parent is neither a `rep:PrincipalEntry` nor access-control content by the composite context |
| 36 | a `rep:PrincipalEntry` whose parent is not named `rep:principalPolicy` |
| 37 | empty `rep:privileges` |
| 38 / 39 | abstract / unknown privilege |
| `Constraint` 21 | missing `rep:effectivePath` |
| `Access` 3 | modify-access-control denied on the effective path (never for the administrative session) |

### 4.5 Other hooks on a principal policy

`UserValidator` (`oak-core` `security/user/UserValidator.java`) sees the
user node changed: `propertyChanged`/`propertyAdded` act only on
`rep:principalName`, `rep:authorizableId`, `jcr:uuid`, `rep:password`,
`rep:disabled` and `jcr:primaryType`, and `childNodeAdded` validates the added
child only if it is itself an authorizable — **an added mixin and policy child
pass**. No index other than the generic ones of §6 is affected.

---

## 5. Session operations on access-control content, and froe's operations

### 5.1 What the JCR session refuses and accepts (generic operations)

`oak-jcr` `jcr/session/ItemImpl.ItemWriteOperation.checkPreconditions` refuses
when **the item the call is made on** is protected; `NodeDelegate.isProtected`
(`jcr/delegate/NodeDelegate.java`) is true when the parent's effective type
declares the child name protected (named or residual definition).
`rep:policy`, `rep:repoPolicy`, every ACE, every `rep:restrictions`, and
`rep:principalPolicy` and its entries are protected; the access-controlled node
is not.

| Generic op (WCE) | JCR call | Oak |
| --- | --- | --- |
| `set` / `remove-property` on an ACL, ACE, `rep:Restrictions`, principal policy or entry | `Node.setProperty` / `Property.remove` | **refused**, `ConstraintViolationException("Item is protected.")` (node protected; also `NodeDelegate.setProperty`'s "Property is protected") |
| `add-node` **under** any of them | `Node.addNode` on the protected parent | **refused** (protected parent) |
| `add-node` of `rep:policy` typed `rep:ACL`, **no** properties, children or mixins, under a node with `rep:AccessControllable` and no policy | `Node.addNode` | **accepted**: the check is on the parent only; `TreeUtil.addChild` gives `:childOrder = []` (WCE §5.4); the validator passes; the hook sees an empty ACL and writes nothing |
| `add-node` of any other AC-typed node | `Node.addNode` | refused at commit: codes 3, 6, 7, 2, 32–34, 36 as applicable (§2.7, §4.4) |
| `remove-node` of a protected AC node | `Node.remove` | **refused** |
| `remove-node` of an ancestor | `Node.remove` | accepted; §3.7 |
| `move` of an ACE, `rep:restrictions` or principal entry | `Session.move` | **refused** (`checkProtectedNode` on the source's parent) |
| `move` of `rep:policy` itself to `<other>/rep:policy` | `Session.move` | the session checks only the two **parents**, so accepted when `<other>` has `rep:AccessControllable` and no policy; otherwise refused at commit (code 6 or 3) |
| `move` / `rename` of an ancestor | `Session.move`, `JackrabbitNode.rename` | accepted; §3.7 |
| `rename` of a protected AC node | `JackrabbitNode.rename` | **refused** (`ItemWriteOperation` on the node) |
| `order-before` among an ACL's children | `Node.orderBefore` on the ACL | **refused** (protected parent) |
| `order-before` of `rep:policy` among its siblings | `Node.orderBefore` on the access-controlled node | accepted; parent `:childOrder` only |
| `copy` of a subtree containing policies | `Workspace.copy` | accepted (only the destination parent is checked, `WorkspaceImpl.copy`); WCE §5.6 rebuild — `TreeUtil.addMixin` per mixin value, `rep:policy` via `TreeUtil.addChild` with `:childOrder` rebuilt in source order, all ACE properties copied — then §2.7 on the copy and §3.7 in that commit |
| `copy` of `rep:policy` itself | `Workspace.copy` | as `move` of `rep:policy`: accepted iff the destination parent has the mixin and no policy |
| `set-mixins` adding `rep:AccessControllable` | `JackrabbitNode.setMixins` | accepted; no hook effect |
| `set-mixins` adding `rep:RepoAccessControllable` to a non-root node | | refused at commit, code 12 |
| `set-mixins` removing `rep:AccessControllable` (or `rep:RepoAccessControllable` on the root, `rep:PrincipalBasedMixin` on a user) from a node holding the policy | `JackrabbitNode.setMixins` | **accepted**: `NodeDelegate.updateMixins` removes the policy child, whose old definition was protected and whose new one (a residual, or none) is not, by `child.remove()` (parent `:childOrder` updated); §3.7 |
| `set` of `jcr:mixinTypes` | | refused already (R-identity-properties) |

froe's generic operations must therefore **refuse exactly the "refused"
rows** (naming the session rule, `R-ac-protected`), and **reproduce the
accepted ones** through §2.7, §3 and §6: subtree move/copy/remove containing
policies, `set-mixins` that drops a policy (lifting WCE §5.7's
"removing would remove items" refusal for this case), and the bare
`add-node`/`move`/`copy` of a `rep:policy` node.

### 5.2 Proposed operations

Field conventions follow `docs/content-edits.md`: paths absolute and
normalized; `"path": null` addresses the repository-level policy; values in the
typed form `{"type":T,"value":v}` / `{"type":T,"values":[…]}`; privilege names
in their JCR form (`jcr:read`), which in a default session equals the Oak form.
An **entry** object is

```json
{"principal":"name","allow":true,"privileges":["jcr:read"],
 "restrictions":{"rep:glob":{"type":"String","value":"/x"},"rep:ntNames":{"type":"Name","values":["nt:file"]}}}
```

with `restrictions` optional. A `"value"` restriction is passed in the
`restrictions` map, a `"values"` one in `mvRestrictions` (§2.6 then fixes the
stored arity). Every operation sees the effect of the ones before it, as
successive calls before one `save()` do.

Common prologue, **P(path)**, the JCR sequence froe mirrors:

```java
AccessControlManager acm = session.getAccessControlManager();
JackrabbitAccessControlList acl = first JackrabbitAccessControlList in acm.getPolicies(path),
    else first one in acm.getApplicablePolicies(path),
    else refuse (R-ac-not-controllable: AC content, colliding child, missing node);
```

| `op` | Fields | Equivalent JCR calls after P(path) | Refused when |
| --- | --- | --- | --- |
| `add-ace` | `path`, entry fields inline | `acl.addEntry(principal, privileges, allow, sv, mv)`; `acm.setPolicy(path, acl)` — **always**, even when `addEntry` answered false (that rewrite may still normalize stored entries, §2.5) | §2.4/§2.6 exceptions |
| `remove-ace` | `path`, entry fields inline | the first entry equal to the described one (principal name, allow, bits of `privileges`, restriction set) → `acl.removeAccessControlEntry(e)`; `acm.setPolicy(path, acl)` | no policy yet; no equal entry |
| `order-ace` | `path`, `entry`, `before` (entry or `null`) | `acl.orderBefore(e, b)`; `acm.setPolicy(path, acl)` | either entry absent |
| `set-acl` | `path`, `entries` (array, may be empty) | remove every entry of `acl`; `addEntry` each given entry in order (so §2.4's merging applies); `acm.setPolicy(path, acl)` | as `add-ace` |
| `remove-acl` | `path` | `acm.removePolicy(path, acl)` with `acl` from `getPolicies` | no policy |

Principal-based family, principal by name (§4.2), prologue **Q(principal)**:
the first `PrincipalAccessControlList` in `acm.getPolicies(principal)`, else in
`acm.getApplicablePolicies(principal)` (the JSP obtains `principal` from
`getPrincipalManager().getPrincipal(name)`):

| `op` | Fields | Equivalent JCR calls after Q |
| --- | --- | --- |
| `add-principal-entry` | `principal`, `effectivePath` (path or `null`), `privileges`, optional `restrictions` | `pacl.addEntry(effectivePath, privileges, sv, mv)`; `acm.setPolicy(pacl.getPath(), pacl)` |
| `remove-principal-entry` | same | remove the equal entry (effective path, bits, restrictions); `setPolicy` |
| `order-principal-entry` | `principal`, `entry`, `before` | `pacl.orderBefore(e, b)`; `setPolicy` |
| `set-principal-policy` | `principal`, `entries` | remove all, `addEntry` each; `setPolicy` |
| `remove-principal-policy` | `principal` | `acm.removePolicy(pacl.getPath(), pacl)` |

Effects are §2.5 / §4.3 on the transient tree; validation is §2.7 / §4.4 at
the end of the batch; the permission store (§3) and indexes (§6) are derived
**once from the whole batch's diff**, never per operation — an `add-ace`
followed by `remove-acl` on the same path leaves the store untouched.

Writing on an authorizable node (an ACL on a user's home, a principal policy)
must be exempted from **R-authorizable** for exactly these operations: the only
validators that act (§4.5, §2.7, §4.4) are reproduced. Paths under
`/jcr:system` follow `write-registration-and-blobs.md` §1.4 (**R-system-protected**
for the protected subtrees, **R-permission-store** for
`/jcr:system/rep:permissionStore`), while froe's own hook output under
`/jcr:system/rep:permissionStore` is exempt from them.

---

## 6. Index effects

`IndexUpdate` (synchronous) sees the session's diff, so it indexes the policy
content the operations write, and **not** the permission store (§3.7).
Nothing in `IndexUpdate`, `VisibleEditor` or `PropertyIndexEditor` excludes
access-control content (IPS §13 item 6). Per synchronous definition (WCE §4):

* **`/oak:index/nodetype`** (`propertyNames = [jcr:primaryType, jcr:mixinTypes]`,
  no `declaringNodeTypes` — `oak-core` `InitialContent.java`): keys
  `rep:ACL`, `rep:GrantACE`, `rep:DenyACE`, `rep:Restrictions`,
  `rep:PrincipalPolicy`, `rep:PrincipalEntry` for the policy nodes, and the
  mixin values (`rep:AccessControllable`, `rep:RepoAccessControllable`,
  `rep:PrincipalBasedMixin`) of the access-controlled node — removed when the
  mixin is dropped, **kept by `removePolicy`** (the mixin stays).
* **`/oak:index/acPrincipalName`** (`AuthorizationInitializer`:
  `createIndexDefinition(index, "acPrincipalName", reindex=true, unique=false,
  [rep:principalName], [rep:DenyACE, rep:GrantACE, rep:ACE])`, so not unique):
  one entry per ACE under the key of its `rep:principalName`.
* **`/oak:index/principalName`** (unique, `declaringNodeTypes =
  [rep:Authorizable]`): **not** affected — ACEs and principal policies are not
  authorizables.
* `uuid`, `reference`: not affected (no `jcr:uuid`, no reference values in
  policy content).
* Asynchronous indexes (Lucene, counter): left to the lane; R-hybrid as before.

An ACL rewrite that reproduces identical ACE nodes yields no index delta; a
regenerated ACE name (§2.5) moves its entries.

---

## 7. Everything refused here

| Name | Predicate | Oak's response |
| --- | --- | --- |
| **R-ac-protected** | a generic operation in a "refused" row of §5.1 | `ConstraintViolationException` ("Item is protected." / "Node … is protected." / "Property is protected") |
| **R-ac-validator** | the batch's final state fails §2.7 or §4.4 | `OakAccessControl0001`–`0013`, `0002`, `0030`–`0039`, `OakConstraint0021` |
| **R-ac-store** | any operation naming a path under `/jcr:system/rep:permissionStore` (enforced as **R-permission-store**, `write-registration-and-blobs.md` §1.4) | `OakConstraint0041` |
| **R-ac-api** | an AC operation whose JCR call throws: node missing (`PathNotFoundException`); target is AC content; policy path mismatch; no policy to remove; entry to remove/order absent; empty or unknown or abstract privilege; restriction unsupported, mistyped, multi-valued for `rep:glob`, or present at repository level | `PathNotFoundException`, `AccessControlException` |
| **R-ac-not-controllable** | P(path) finds neither a policy nor an applicable one (a child named `rep:policy`/`rep:repoPolicy` without the mixin) | no policy to edit |
| **R-ac-principal** | principal-based operation for a name that is not a system user at or below `/home/users/system/sling` | no policy offered (§4.2) |
| **R-ac-workspace** | `/jcr:system/rep:permissionStore/default` does not exist | Oak's hook would fail writing under a missing node |
| R-version, R-system-protected, R-permission-store, R-copy, R-hybrid | unchanged (WCE §3.12, `write-registration-and-blobs.md` §1.4): AC operations on or under versionable/checked-in nodes, under the protected `/jcr:system` subtrees or the permission store, a copy after a change to its source, a hybrid definition covering the content | as there |

**R-access-control is withdrawn** and replaced by the rows above. Its
name-based predicates survive only where a generic operation hits
R-ac-protected or R-ac-validator.

---

## 8. Interop tests

The harness `crates/froe-cli/tests/interop/phase_content_edit.rs` runs the
same batch through froe and through the probe JSP, then compares digest lines.
Two extensions are needed:

1. **Probe operations.** Add JSP branches calling exactly the sequences of
   §5.2 (`import="javax.jcr.security.*,org.apache.jackrabbit.api.*,org.apache.jackrabbit.api.security.*,org.apache.jackrabbit.api.security.authorization.*,java.security.Principal"`).
   Principals: `((JackrabbitSession) s).getPrincipalManager().getPrincipal(name)`,
   falling back to an anonymous `java.security.Principal` returning the name
   (an anonymous class, not a lambda, to stay within the JSP compiler's
   source level). `path` empty in the probe line means `null`. Privileges:
   `acm.privilegeFromName`. Restrictions: `vf.createValue(text, type)`.
2. **Comparison scope.** Besides every line naming the edited subtree,
   compare every line at or below
   `/jcr:system/rep:permissionStore/default/<p>` for each test principal `p`.
   Use principal names unique to the test (e.g. `froe-ac-a`, `froe-ac-b`,
   `froe:ac/c`) so nothing Sling writes at boot shares their principal nodes,
   and both sides start from the same extracted store so `rep:numPermissions`
   starts equal.

Setup (through Sling, so the base is Oak's): nodes `/content/froe-edits/acl`,
`…/acl/child`, `…/tree/a/b`, `…/Aa`, `…/BB` (equal `String.hashCode` suffixes,
so `…/Aa` and `…/BB` collide: `"Aa".hashCode() == "BB".hashCode() == 2112` and
the prefixes are equal), all `nt:unstructured` (orderable, so `:childOrder`
effects show); policies created by the probe on `…/tree/a` and `…/tree/a/b`
for `froe-ac-a`. Each row below is **its own batch**, applied in sequence to
both stores and compared after each — the permission store is derived per
batch (§3.1), so folding rows into one batch would net their effects out.

| # | Batch | Proves |
| --- | --- | --- |
| A1 | `add-ace` `…/acl` allow `froe-ac-a` `[jcr:read, jcr:write]`; `add-ace` deny `froe-ac-b` `[jcr:removeNode]` with `rep:glob "/x"`; `add-ace` allow `froe-ac-a` `[jcr:read]` with `rep:ntNames ["nt:file"]` | mixin appended, `rep:policy` appended to the parent's `:childOrder`, names `allow`/`deny1`/`allow2`, `rep:privileges` order `[jcr:write, jcr:read]`, restriction arity, permission entries `0`, `1`, `2` split by principal, new principal nodes with `rep:numPermissions = 1`, `nodetype` and `acPrincipalName` entries |
| A2 | `add-ace` allow `froe-ac-a` `[jcr:versionManagement]` (no restrictions) on the A1 result | in-place merge into `allow`; same-bucket privilege order (`jcr:read`/`jcr:versionManagement`) from the privilege-tree enumeration |
| A3 | `add-ace` deny `froe-ac-a` `[jcr:write]` | complementary adjustment of `allow` to `[jcr:read]`, new `deny3` appended |
| A4 | `add-ace` repeating an existing entry | no change at all (or only normalization), no permission-store delta |
| A5 | `order-ace` (last entry before the first), then `remove-ace` of the `froe-ac-b` entry | renaming by position, `:childOrder`, permission-entry indexes rewritten, `froe-ac-b`'s hash node removed with `rep:numPermissions` set to `0` (not removed) |
| A6 | `set-acl` `…/acl` with `entries: []` | empty ACL; every principal removed |
| A7 | `remove-acl` `…/acl` | `rep:policy` gone, mixin and its `nodetype` entry kept, parent `:childOrder` updated |
| A8 | `add-ace` `path: null` allow `froe-ac-a` `[jcr:namespaceManagement]`; `add-ace` `path: "/"` allow `froe-ac-b` `[jcr:read]` | repository policy (`rep:RepoAccessControllable`, `rep:repoPolicy`, hash `0`), root policy (hash `47`); pure additions, so no `""`-key collision (A13 has one). The root may already hold a Sling-written policy, which the rewrite normalizes: for this row also compare `/rep:policy`, `/rep:repoPolicy`, the root's `jcr:mixinTypes` and `:childOrder`, and the store subtree of **every** principal those ACLs name |
| A9 | `add-ace` allow `froe-ac-a` `[jcr:all]` | single name `jcr:all`; store value `[-1]` |
| A10 | `add-ace` for principal `froe:ac/c` | escaped principal node `froe%3Aac%2Fc` |
| A11 | `add-ace` `froe-ac-a` on `…/Aa` and on `…/BB`; then `remove-acl` `…/Aa` | collision child `c0`, then its promotion to the hash node |
| A12 | `add-ace` `froe-ac-a` on `…/AaAa`, `…/BBBB`, `…/AaBB`, `…/BBAa`; then `remove-acl` `…/AaAa` and `…/BBBB` in one batch; then `remove-acl` `…/AaBB` | three collision children; the first in enumeration order promoted with the others re-attached, a collision child removed below the promoted node, then a second promotion |
| A13 | `remove-ace` `froe-ac-b` `[jcr:read]` at `/` and `remove-ace` `froe-ac-a` `[jcr:namespaceManagement]` at the repository, one batch | both removals keyed `""`; the repository policy's survives, `froe-ac-b`'s root entry stays (§3.1) |
| S1 | `move` `…/tree` → `…/moved` | removal at both old paths, writes at both new paths, counters net zero, `:source-path`, index moves |
| S2 | `rename` `…/tree/a` → `z` | as S1 within the parent; `:childOrder` position kept |
| S3 | `copy` `…/tree` → `…/tree-copy` (first in its batch) | rebuilt policies with `:childOrder`, entries at the copy's paths, existing ones untouched |
| S4 | `remove-node` `…/tree` | every contained ACL removed from the store |
| S5 | `set-mixins` `…/tree/a` without `rep:AccessControllable` | policy dropped by the mixin removal; store entries removed |
| S6 | `add-node` `…/acl/rep:policy` `rep:ACL` on a node that has the mixin and no policy | the accepted bare policy node: `:childOrder = []`, no store delta |
| P1 | (only if principal-based is in scope, Q3) `add-principal-entry` for a probe-created system user under `/home/users/system/sling` with `effectivePath "/content/froe-edits"` and one with `null` | mixin on the user node, `rep:principalPolicy`, `entry0`/`entry1`, `rep:effectivePath` `""`, no store delta |

Refusal cases, run against a store holding the A1 policy (froe must refuse
with the head unmoved, naming the rule; the probe confirms Oak fails the same
batch):

| Batch | Expected |
| --- | --- |
| `set` `rep:principalName` on `…/acl/rep:policy/allow` | R-ac-protected |
| `remove-node` `…/acl/rep:policy` | R-ac-protected |
| `add-node` `…/acl/rep:policy/allow9` `rep:GrantACE` | R-ac-protected |
| `move` `…/acl/rep:policy/allow` → `…/allow` | R-ac-protected |
| `add-ace` with privilege `jcr:nonsense` | R-ac-api |
| `add-ace` `path: null` with `rep:glob` | R-ac-api |
| `add-ace` with `rep:glob` of 21 `*` | R-ac-validator (code 1) — the API accepts it; the commit refuses |
| `set-mixins` `…/acl` adding `rep:RepoAccessControllable` | R-ac-validator (code 12) |
| `add-node` `…/x/rep:policy` `rep:ACL` where `…/x` lacks the mixin | R-ac-validator (code 6) |

---

## 9. Corrections to `write-content-edits.md`

1. **§3.7.3 and §3.12 R-access-control** are replaced by §3 (reproduce
   `PermissionHook`) and the refusals of §7.
2. **§3.8**: `AccessControlValidator` and `PolicyValidator` are reproduced
   checks (§2.7, §4.4), not refusals by name. `PolicyValidator` codes 32 and 34
   apply to nodes named `rep:principalPolicy`/`rep:restrictions` anywhere in
   content.
3. **R-authorizable** must not refuse the AC operations of §5.2 on
   authorizable nodes (§4.5).
4. **R-system-protected** and **R-permission-store**
   (`write-registration-and-blobs.md` §1.4) must exempt froe's emulated hook output under
   `/jcr:system/rep:permissionStore`.
5. **§5.7**: a `set-mixins` that removes a policy-declaring mixin is
   reproduced (the policy child is removed), not refused.
6. **Order of froe's commit emulation**: session operations → validators
   (including §2.7, §4.4) → `IndexUpdate` over the session diff →
   `PermissionHook` over the same diff, its writes excluded from every index.

## 10. Open questions

1. *Resolved:* the diff visiting order at the root and a hash node's
   enumeration order are Oak's own and deterministic (§3.1, §3.5); froe
   reproduces both (formerly the refusals R-ac-root and R-ac-collision).
2. *Resolved with 1.*
3. **Composite permission outcome** for the administrative session (WCE §7
   item 4) remains untraced; it decides nothing written here.

## Questions for the user

1. **Root and repository policy in one batch**: *decided — reproduce* Oak's
   lost update: the repository policy's removal survives (§3.1, interop A13).
2. **Removal from a hash node with several collision children**: *decided —
   reproduce* Oak's promotion order (§3.5, interop A12).
3. **Principal-based policies** (§4, `*-principal-*` operations): ship them in
   the same plan as the node-based family, or later? Oak accepts them, so
   until shipped they are a gap, but they touch system users only.
   *Recommended default: ship node-based operations and the generic subtree
   reproduction first, and the principal-based family as a follow-up task in
   the same plan.*
4. **`add-ace` when the entry is already present**: call `setPolicy` anyway
   (Oak's rewrite may normalize stored entries) or skip it? *Recommended
   default: always call it*, so froe's semantics equal the simplest JCR idiom
   and the probe mirrors it line for line.

## 11. Invariants

1. **An ACL write rewrites the whole ACL** from its read form (§2.5).
2. **The permission store is derived once per commit from the batch's diff**
   (§3.1), with deletions applied before updates, and is never indexed.
3. **Entry index = position among all ACEs**; the hash node is
   `String.valueOf(path.hashCode())` under the escaped principal name.
4. **`rep:privileges` in content is a name set in Java `HashSet` order; in
   the store it is `LONGS`, `[-1]` for `jcr:all`.**
5. **Subtree operations act on every contained ACL**, at old and new paths, and
   re-run §2.7 on every added ACL.
