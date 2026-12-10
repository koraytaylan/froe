# Question log: WP3 — hash collections

This is the question log for WP3 ([`process.md`](../process.md) §2.3),
covering [`spec-java-hash-collections.md`](../spec-java-hash-collections.md).

No questions went to the dirty-room analyst. Every point the spec left open
was settled by a black-box probe in the pinned image instead; they are
recorded below so the analyst can fold them into the spec. The analyst
folded every row into the spec on 2026-12-10.

## Points settled by probe (spec silent or marked "verify by probe")

| Spec reference | What was open | Probe and case ids | Observed behaviour |
|---|---|---|---|
| §3.1 copy sizing | `putAll` into a presized map that has no table yet | `HashOrderProbe.java`, `put-all/*/N2/-1/*`, `put-all/*/N64/-1/*` | The first table takes the larger of the presized capacity and the smallest power of two ≥ ceil(size / 0.75) of the argument. A plain `new HashMap()` takes the latter alone, so a copy of a 2-entry map has capacity 4, not 16. |
| §3.1 `new HashSet(collection)` | Sizing marked "verify by probe" | `HashOrderProbe.java`, `sizing/copy-set/*` | As the spec states: a map presized to ceil(max(size, 12) / 0.75), then one `add` per element in the collection's order. |
| §3.2 `putAll` | Whether `HashSet.addAll` pre-grows like `HashMap.putAll` | `HashOrderProbe.java`, `put-all/set/*` | It does not: `addAll` is one `add` per element. Only `HashMap.putAll` doubles up front. |
| §4.3, fine point | Colour handling when the replacement becomes the root | `HashOrderProbe.java`, `tree-remove/*`; fuzz | Textbook CLRS RB-DELETE / RB-DELETE-FIXUP (successor takes the deleted node's place and colour; the fixup ends by colouring its node black) reproduces every order. |
| §4.5 | A tree slot of six keys or fewer whose keys all go to one half | `HashOrderProbe.java`, fuzz | It becomes a plain slot like any other half of six or fewer. A larger tree whose keys all go to one half stays the same tree. |
| §5 crowded growth | Whether the ×8 growth is one transfer or repeated doublings | `ConcurrentSetProbe.java`, `equal-hashes/*`, `re-add/*`; fuzz | Repeated doublings, each splitting slots by the tail rule, reproduce every order. The crowded rule is applied before the size check of the same `add`. |
| §5 tree split | "a larger half is a (re-built) tree": whether a tree whose keys all go to one half is rebuilt | `ConcurrentSetProbe.java`, full local corpus seed 2001 case 8613 (committed as `concurrent-set-regressions.tsv.gz`) | Not rebuilt: the same tree, shape included, moves to that half, as §4.5 says for `HashMap`. Rebuilding changes later "small tree" decisions; the first model did and missed this one case of 10^6. A half of a genuine split with more than six keys is rebuilt. |
| §5 `addAll` | Oak opens a directory with `addAll` | `ConcurrentSetProbe.java`, `add-all/listing`; fuzz `a` | One `add` per element, in the list's order. |
| §6 descending walk | Where an odd salt's walk starts | `ImmutableSetProbe.java`, 50 local launches (23 explained by an even value, 27 by an odd one) | From the start position the salt scales to, stepping down before each read (so the start position is read last). Every launch's 329 orders are explained by one value under the §6 model. |

## Corrections (probe contradicts spec)

None: no probe contradicted a spec statement.
