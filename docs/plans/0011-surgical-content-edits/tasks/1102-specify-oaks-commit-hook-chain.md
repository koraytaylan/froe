---
id: specify-oaks-commit-hook-chain
title: Specify Oak's Commit Hook Chain For Content Edits
workstream: "0011"
kind: task
depends_on: []
gated: false
touches:
  - docs/analysis/write-content-edits.md
  - docs/analysis/README.md
status: done
merged_as: "bc06ae9"
---
# Specify Oak's Commit Hook Chain For Content Edits

froe's standard is exact reproduction specified from the pinned sources. Write `docs/analysis/write-content-edits.md` from Oak 1.90.0 (the interop image's version) and the Sling launcher the fixture uses, so every later task implements against a cited specification rather than memory.

**Steps:**

1. Enumerate the `CommitHook`, `EditorProvider` and `ValidatorProvider` chain a JCR `Session.save()` runs on a segment-tar store under that Sling configuration, with source citations, in execution order.
2. For each hook, state its effect on a diff of the shapes the edit model produces, and assign a disposition — reproduce, leave to the async lane, or refuse by name — with the argument for it. Record precisely the predicates that trigger each refusal (path prefixes, node types, property names).
3. Specify incremental `IndexUpdate` for the property family: how `PropertyIndexEditor` derives before/after keys, prunes empty `:index` ancestors in the mirror strategy, updates a unique `entry`, maintains `:references`/`:weakreferences`, and calls `ApproximateCounter.adjustCountSync`; cross-reference plan 0007's rebuild sections so the derivation is shared, not restated.
4. Specify `TypeEditor`'s checks for an added or changed node, `ReferenceEditor`'s integrity check on removal, `NameValidator`'s name rules, and `:childOrder` maintenance on add, remove, rename, move and reorder.
5. Specify JCR workspace-copy semantics for referenceable nodes (fresh `jcr:uuid`, in-subtree REFERENCE remap) and the move semantics `MoveTracker` gives the index editor (removal plus addition).
6. Add the document to `docs/analysis/README.md`.

- **Done when:** every hook in the enumerated chain has a disposition with a source citation, and each "reproduce" disposition specifies the exact bytes or check it implies.
