# Scope — Plan 0012

> No gaps: every edit Oak 1.90.0 accepts through an admin JCR session under the pinned Sling wiring, `froe apply` reproduces; every edit Oak rejects, froe refuses with the failure Oak would raise. A change to a versionable node creates a new version.

## Why this plan

Plan 0011 shipped surgical edits and refused, by name, everything Oak's commit would shape in a way froe did not reproduce: versionable nodes, access control, users, `/jcr:system`, index definitions, value constraints froe could not evaluate, autocreated timestamps, some copy and reorder orders, atomic counters, locks, new binaries in a data store. The user's direction is that none of that stays open, and that a change to a versionable node simply creates a new version. Seven specifications (commit `a07ba1d`) settle each behaviour against the pinned Oak source:

| Area | Specification |
| --- | --- |
| Session layer | [`write-session-semantics.md`](../../analysis/write-session-semantics.md) |
| Regular expressions | [`java-regex.md`](../../analysis/java-regex.md) |
| Index lifecycle | [`write-index-lifecycle.md`](../../analysis/write-index-lifecycle.md) |
| `/jcr:system`, registration, data store | [`write-registration-and-blobs.md`](../../analysis/write-registration-and-blobs.md) |
| Versioning | [`write-versioning.md`](../../analysis/write-versioning.md) |
| Access control | [`write-access-control.md`](../../analysis/write-access-control.md) |
| Users and groups | [`write-user-management.md`](../../analysis/write-user-management.md) |

## In scope

- **Session layer.** Save boundaries (a `copy`, `lock`, `unlock` or registration commits on its own after an implicit save; froe still moves the head once, running every commit check at each boundary); the session's protected-item and type-conversion checks on every generic operation; autocreated values from `--user` (default `admin`), `--now` (default the host clock) and `--time-zone`; mixin removal with Oak's property and child removal; `set-primary-type`; in-session child order through an exact Java `HashMap` iteration emulation shared by every area that needs Java hash order; `lock`/`unlock`; atomic counters consolidated synchronously; Oak's default primary type for a node without one; `add-node` without `primaryType`; every value constraint.
- **`java.util.regex`**, exact, for value constraints, `valuePattern`, `isRegexp` names, aggregates and Lucene `valueRegex` — plans 0007 and 0010's regex refusals are lifted too. A pattern deep enough that Java's own outcome depends on its thread stack is refused.
- **Index lifecycle.** Definitions added, changed, removed, renamed, moved and copied, anywhere in the tree; synchronous reindex inside the commit; nested definitions; the disabler; synchronous counters; mounts; hybrid Lucene `:property-index` with its uniqueness lookup through a read-only Lucene term reader; a synchronous Lucene definition rebuilt whole by plan 0010's reindex (equal to Oak's by document enumeration, as plan 0010 proved).
- **`/jcr:system` and registration.** The items an admin session may change there; `register-namespace`, `unregister-namespace`, `register-node-types` (CND or JSON), `unregister-node-types`, `register-privilege`, with Oak's compiled registry, repository re-validation and `jcr:all` maintenance.
- **File data store.** New binaries written into a FileDataStore directory (`--data-store`, `--data-store-min-record-length`, `--data-store-length-in-id`), SHA-256 ids, temp file plus atomic rename, `0x` inline ids.
- **Versioning.** Version histories for new versionable nodes, automatic check-in of every versionable node whose frozen state the batch changes (check-out first when checked in, so the result equals Oak's checkpoint or checkout–save–checkin sequence), orphaned-history cleanup, versionable paths, copy and move effects; `--no-auto-version` for Oak's plain save; explicit `checkin`, `checkout`, `checkpoint`, `restore`, `add-version-label`, `remove-version-label`, `remove-version` operations.
- **Access control.** `PermissionHook` and the permission store for every edit shape, including subtrees that contain policies; `add-ace`, `remove-ace`, `order-ace`, `set-acl`, `remove-acl`, and the principal-based family.
- **Users and groups.** `create-user`, `create-system-user`, `create-group`, membership, passwords (plaintext hashed offline, or Oak's hash format accepted), disable, impersonation, profile properties, removal; the user, cache, token and external-identity validators.
- **Open points of plan 0011.** Guard neutralization for every guard of both plans, the full `interop_full` chain, and plan 0011's task records.

## Decisions taken (the specifications' recommended defaults)

- A batch is one head move, however many Oak commits its save boundaries stand for.
- A newly created versionable node gets its history and root version, not a first version. A pure move or rename creates no version. Automatic versioning is on by default.
- `jcr:created` and other generated times are written in the `--time-zone` (default UTC) at millisecond precision; the outcome prints every generated identifier, time, seed and password salt, and optional operation fields fix them so a batch can be replayed exactly.
- Refused because Oak's own result would depend on diff order, stack depth, or a Java hash collision whose probability is under one in a billion: root and repository policy changed in one batch, removal from a permission-store hash node with several collision children, chained restore and `removeExisting`, the two user-management hash corner cases, regex stack exhaustion, copies out of version storage, and explicit version operations placed after content operations. Added while closing the last gaps: a repository-wide type check reaching a typeless node whose parent gives it more than one default type (`R-no-primary`; the order is that of the registry Oak rebuilds in a hash map), a privilege aggregation deeper than 1024 levels (`R-privilege-depth`) and a Lucene `function` nested past 1000 levels (`R-java-stack-depth`), both stack depth, and an absolute intermediate path cut inside a supplementary character (`R-um-path`), which Oak stores under a hash its own lookups miss. Refused because the image's extraction of a binary would depend on its JVM rather than the binary (`R-tika-undecidable`, naming which: stack depth, heap, the 60 s timeout, a PDFBox hang, static state an earlier parse left), and a definition with its own `tika/config.xml`, whose classes resolve against the consumer deployment (`R-tika-config`).
- Correction: a copy out of the permission store is not refused — `PermissionStoreValidatorProvider` guards only changes below the store, so Oak accepts it and froe reproduces it. Registrations are save boundaries, not a prefix of the batch (`R-registration-order` is withdrawn).
- Binary text and custom analyzers on the synchronous Lucene path are built: Oak's `FulltextBinaryTextExtractor` over the image's Tika parsers (`maxExtractLength`, the extracted-text cache, metadata reused across a property's values, `TextExtractionError`), and the `analyzers` node through the custom-analysis port (`LimitTokenCountAnalyzer`, mid-stream exceptions failing the commit as Oak's do). `function`, `dynamicBoost`, `similarityTags`, `useInSimilarity`, the `Lucene46` and `compressingCodec` codecs — no codec is a refusal: a read-only 4.x codec fails with Lucene's `UnsupportedOperationException` once a document reaches the writer, an unregistered name with `Codec.forName`'s `IllegalArgumentException` — a `maxFieldLength` of zero and the dropped document of the former `R-sync-lucene-dropped-document` are built; `R-sync-lucene` and `R-tika-parser` are gone. Not yet built, and refused by name until they are: a parse froe's Tika port records as not reproduced (`R-tika-gap`) and an analyzer it does not build (`R-analysis-gap`: a Hunspell file Lucene refuses to parse, a Hunspell factory without `affix`, an analyzer resource in an external blob store, an `IllegalArgumentException` mid-document). (The old-format definition — `R-hybrid-definition`, and the former `R-sync-lucene` case without `indexRules` — is built: Oak's rewrite on the synchronous path, Oak's own F-9 failure on the hybrid one.)
- Members Oak's best-effort import skips are reported, not refused.

## Out of scope

- Online writes; observation and workflow side effects (no live instance).
- S3 and Azure blob stores: Oak cannot write them without the service; refused with that reason.
