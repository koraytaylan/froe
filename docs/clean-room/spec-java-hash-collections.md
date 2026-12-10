# Clean-room specification: Java hash-collection iteration order (JDK 21.0.10)

Covers `java.util.HashMap` / `HashSet`, `ConcurrentHashMap.newKeySet()` driven
by one thread, `Set.copyOf` / `Set.of` (the per-JVM salt), the key hash
functions they depend on (`String`, `Long`, `Integer`, PDFBox `COSObjectKey`)
and the `toString` formats of `AbstractMap` / `AbstractCollection`.

Everything below is stated as observable behaviour of the pinned image's JDK
(Temurin 21.0.10 in `apache/sling@sha256:8722cd66…`). The Javadoc of these
classes guarantees **no** iteration order; the order is nevertheless a
deterministic function of the operation history (except `Set.of`/`Set.copyOf`,
see §6), Oak / Lucene / PDFBox / Tika persist or print it, and froe must
reproduce it exactly. Statements marked *(verify by probe)* were obtained from
the existing implementation and must be re-established black-box with the
probe plan in §9 before relying on them.

Vocabulary used throughout (not JDK names):

* **h(k)** — the key's 32-bit `hashCode()` (§2).
* **s(k)** — the *mixed hash*: h(k) XOR (h(k) shifted right, unsigned, by 16).
  For the concurrent set (§5) additionally ANDed with 0x7FFFFFFF.
* **capacity C** — always a power of two. **slot(k) = s(k) AND (C − 1)**.
* **slot sequence** — the order in which a slot's keys are iterated.
* **limit(C)** — floor(0.75 × C) (C=1→0, 2→1, 4→3, 8→6, 16→12, …).

---

## 1. Scope — who needs what

Implement only this surface. "Order" means the iteration order of keys
(entries iterate identically; values never influence order).

| Consumer (froe path, under `crates/froe/src/`) | Collection & key type | Operations needed |
|---|---|---|
| `writer/content_edit/tree/session_builder.rs`, `tree/child_order.rs` (touched children → rebuilt `:childOrder`) | HashMap\<String\> | new, put, contains/get, remove, copy-construct, iterate |
| `writer/content_edit/access_control/permission_store.rs`, `privileges.rs` (`rep:privileges` order) | HashMap / HashSet\<String\> | new, put/add, removeAll (remove), iterate |
| `writer/content_edit/system/namespaces.rs` (presized 2), `system/compile.rs` (copy-construct) | HashMap\<String\> | new, new(cap), put, copy, iterate |
| `writer/content_edit/users/membership.rs` (presized `1 + floor(4n/3)`), `users/calls.rs` | HashMap / HashSet\<String\> | new(cap), put, remove, iterate, len |
| `writer/content_edit/index_maintenance/{hybrid,disabler,property}.rs`, `version/checkin.rs` | HashMap / HashSet\<String\> | new, new(cap), add, iterate |
| `writer/index/lucene_data_store.rs` | HashMap\<String\> | new, new(16), put, iterate |
| `index/lucene/documents/document_maker/{aggregation,facet_build}.rs`, `documents/old_format.rs`, `index/lucene/incremental/mod.rs`, `index/lucene/writer/{codec,flush,inverted}.rs`, `index/property/key_encoding.rs` | HashMap / HashSet\<String\> | new, put/add, iterate |
| `index/lucene/codec/segment_info.rs` (`new HashSet<>(collection)`) | HashSet\<String\> | copy-from-collection sizing (§3.6), add, iterate |
| `index/lucene/codec/doc_values.rs` (`HashSet<Long>` → table order and ordinals) | HashSet\<Long\> | new, add, iterate — **tree bins occur in real fixtures** |
| `index/lucene/documents/old_format.rs` (`Set.copyOf(HashSet)`) | Set.copyOf over HashSet\<String\> | §6 |
| `index/lucene/analysis/custom/arguments.rs` (`Unknown parameters: {…}` message, leftover iteration) | HashMap\<String,String\> built from empty, puts + removes | iterate, `toString` |
| `writer/index/lucene_directory.rs`, `lucene_directory/listing.rs` (`dirListing`) | ConcurrentHashMap.newKeySet\<String\> | add, remove, iterate (§5) |
| `tika/pdf/parser/{xref,rebuild,resolver,document}.rs` | HashMap\<Long\> and HashMap\<COSObjectKey\> | new, put, remove, putAll, clear, iterate |
| `tika/pdf/extract/embedded.rs` | HashMap\<String\> | new, put, iterate |
| `tika/pdf/font/{cid_metrics,truetype,ttf/mod,cff/charset,type1_program/*}.rs` | HashMap\<Integer\> and HashMap\<String\>, `new HashMap()` and `new HashMap(250)` | put, iterate (CID width sum is a floating-point sum **in iteration order**, so order changes the result) |
| `tika/flv/amf.rs`, `tika/mime/media.rs` (via `tika/jlang`) | HashMap\<String,Object\> keyed by arbitrary UTF-16 (lone surrogates possible) | new, put (replace keeps place), iterate, `AbstractMap.toString` / `AbstractCollection.toString` |
| `hashing.rs` (also map-record hashing, Oak `MapRecord`) | `String.hashCode`, `String.compareTo` | §2 |
| `tika/ttf/cmap.rs` (heap accounting only) | capacity growth of `new HashMap(n)` | §3.1–3.3 capacity rule only |

Not needed: null keys/values, custom load factors (every caller uses 0.75),
`LinkedHashMap`/`TreeMap` (insertion order / sorted order; trivial), removal
through an iterator, `compute*`/`merge`, concurrent access, serialization,
key types other than those listed (in particular no key type for which two
distinct keys compare equal — §4.6).

---

## 2. Key hash functions and comparison

All public, documented in the Javadoc of the class concerned:

* **String.hashCode** — `s[0]·31^(n−1) + s[1]·31^(n−2) + … + s[n−1]` over the
  string's UTF-16 code units, 32-bit two's-complement wrapping; empty string
  → 0 (Javadoc `java.lang.String#hashCode()`). A supplementary character
  contributes its two surrogates separately. A "Java-only" name (froe's
  representation of a Java string holding an unpaired surrogate,
  `crate::java_name`) hashes over the units of the Java string it stands
  for, never over its stored replacement form.
  Vectors (pinned in `hashing.rs` tests): "" → 0, "a" → 97, "hello" →
  99162322, "Aa" = "BB", "jcr:primaryType" → 1317115067, U+1D54A → 1772469.
* **String.compareTo** — lexicographic by UTF-16 code unit, shorter prefix
  first (Javadoc `String#compareTo`). Differs from code-point order for
  supplementary characters (surrogates 0xD800–0xDFFF sort below U+E000…U+FFFF).
* **Long.hashCode** — `(int)(v XOR (v >>> 32))` (Javadoc `Long#hashCode()`).
  Vectors: −1 → 0, 2^32 → 1, 0xFFFFFFFF → −1, Long.MIN_VALUE → Integer.MIN_VALUE,
  (7<<32)|7 → 0. **Long.compareTo** — numeric.
* **Integer.hashCode** — the value. **Integer.compareTo** — numeric.
* **COSObjectKey** (PDFBox, Apache-2.0, a consumer-side definition): hash =
  Long.hashCode of `(objectNumber << 4) + generation` (64-bit wrapping);
  compareTo = by object number, then generation.

---

## 3. HashMap / HashSet: observable model

`HashSet<E>` behaves exactly as the key set of a `HashMap<E, constant>` with
the same constructor arguments; everything below applies to both.

### 3.1 Capacity at creation

* `new HashMap()` / `new HashSet()` — no table until the first insertion; the
  first insertion creates capacity **16**.
* `new HashMap(n)` / `new HashSet(n)` — no table until the first insertion;
  then capacity = smallest power of two ≥ n, with n = 0 or 1 giving **1**,
  capped at 2^30. (`new HashMap(2)` → 2, `(16)` → 16, `(17)` → 32, `(250)` → 256.)
* Copy construction `new HashMap(m)` (and `putAll` into a map that has no
  table yet): capacity on first insertion = smallest power of two ≥
  **ceil(size(m) / 0.75)** computed in double precision (JDK 19 and later;
  older JDKs used `floor(size/0.75f + 1)`, which differs e.g. at size 6, 12,
  24 — see risk note in §10). Then every entry of `m` is put **in `m`'s
  iteration order**. A `putAll` into a map presized with `new HashMap(n)`
  that has no table yet takes the **larger** of the presized capacity and
  that ceil-based capacity; a plain `new HashMap()` takes the latter alone,
  so a copy of a 2-entry map has capacity 4, not 16 (probed, WP3:
  `put-all/*/N2/-1/*`, `put-all/*/N64/-1/*`).
* `new HashSet(collection)` = a map created as `new HashMap(ceil(max(size, 12) / 0.75))`
  (so capacity ≥ 16), then `add` of each element in the collection's
  iteration order (JDK 19+ behaviour; probed, WP3: `sizing/copy-set/*`).

### 3.2 Growth

* After an insertion of a **new** key, if size > limit(C), capacity doubles
  (once). Replacing the value of an existing key is not an insertion and
  never grows or reorders.
* Removal and `clear()` never shrink the table. `clear()` empties the map but
  **keeps the current capacity** (a later insertion does not go back to 16).
* `putAll(m)` into a map that already has a table: **before** inserting
  anything, the capacity doubles repeatedly while size(m) > limit(C) (note:
  compares the *argument's* size, not the combined size); then each entry of
  m is put in m's iteration order with the normal rules.
* `HashSet.addAll(c)` does **not** pre-grow: it is one `add` per element in
  c's order (probed, WP3: `put-all/set/*`). Only `HashMap.putAll` doubles up
  front.

### 3.3 Doubling preserves relative order

When capacity doubles from C to 2C, every slot i splits into slot i and slot
i + C: keys with (s AND C) = 0 stay, the others move up; **each half keeps the
relative order the keys had in slot i**. (Tree slots: §4.5.)

Consequence (closed form, valid while no slot is ever a tree, §4): a map
built from empty or presized by puts and removes iterates by ascending
(slot under final capacity, first-insertion index of the key). A copy
`new HashMap(m)` with capacity C′ iterates by (s AND (C′−1), s AND (C−1),
insertion index in m), C the source's capacity. froe's
`writer/content_edit/tree/session_order_tests.rs`,
`writer/content_edit/system/tests.rs` and `index/lucene/analysis/custom/arguments.rs`
use this closed form.

### 3.4 Insertion into a plain (list) slot

* A new key is appended to the **end** of its slot sequence.
* Re-putting an existing key keeps its position.
* Removal deletes the key from its slot sequence; the others keep order.
* Long-slot rule: if a new key is appended to a slot that already held **8 or
  more** keys (so it now holds ≥ 9):
  * if C < 64: the table doubles once (§3.3) — no tree. This happens before
    the size check of §3.2, so one insertion can double the table twice;
  * if C ≥ 64: the slot becomes a **tree slot** (§4).
  The rule fires on every such append, so a slot that stays crowded after a
  doubling triggers it again on the next append into it.

### 3.5 Iteration

Slots in ascending index 0 … C−1; within a slot, its slot sequence.

### 3.6 Worked examples

(The R-entry tests these were first pinned by were deleted unread by WP3;
the cases are covered by the WP3 probe corpus, §10.)

* 16 buckets, keys "width","height","duration","framerate","a","b" put in
  that order iterate `duration, a, b, framerate, width, height`.
* `rep:privileges` built-in names' slots under 16/32/64:
  `writer/content_edit/access_control` spec table.
* 13th insertion doubles 16→32, 25th → 64.

---

## 4. Tree slots (treeified bins) — required, and they do occur

Tree slots arise from ≥ 9 keys sharing the low 6+ bits of s(k) at capacity ≥ 64.
They occur in real data: Lucene doc-values `HashSet<Long>` of the fixture
`fixtures/lucene-4-7-table-compressed` (slot 0 of many small longs), PDF CID
width maps, adversarial node names ("Aa"/"BB" words), group-member IDs.
The resulting order is deterministic (identity hashes are never consulted
because no two distinct keys of the supported types compare equal).

A tree slot's iteration order is still a single sequence, but where keys land
in it is governed by an auxiliary **red-black search tree** over the slot's
keys. The red-black tree is the textbook structure of Cormen, Leiserson,
Rivest & Stein, *Introduction to Algorithms* (CLRS), chapter 13: insertion
with the standard insert-fixup, deletion with the standard delete-fixup, a
node with two children being replaced by exchanging it with its in-order
successor. The order of the search tree:

* compare first by **s(k) as a signed 32-bit integer**, ascending;
* for equal s(k), by the key type's `compareTo`;
* when descending to insert key x at node p: go right if x orders after p,
  otherwise left.

Observable rules *(each verify by probe; the corpus in §9 pins them)*:

### 4.1 Becoming a tree
The keys of the slot are inserted into an empty red-black tree one by one, in
the slot's current sequence order. Afterwards the tree's **root key is moved
to the front** of the slot sequence; all other keys keep their order.
Example (first pinned by a deleted R-entry test; now in the WP3 corpus):
nine keys inserted in ascending tree order → the fourth key (the root of the
CLRS tree after ascending inserts 1…9) iterates first, then keys 1,2,3,5,…,9.

### 4.2 Inserting a new key into a tree slot
The key is attached to the tree as a leaf under some parent P (before any
rebalancing). In the slot sequence it is placed **immediately after P**.
Then the tree is rebalanced (insert-fixup) and the (possibly new) root key
is moved to the front of the sequence. Re-putting an existing key changes
nothing.

### 4.3 Removing a key from a tree slot (`Map.remove` / `Set.remove`)
1. The key is deleted from the slot sequence (others keep order).
2. If the tree **as it stood before this removal** is "small" — its root has
   no right child, or no left child, or its root's left child has no left
   child — the slot stops being a tree: it becomes a plain slot holding the
   remaining keys in their current sequence order. Done.
3. Otherwise the key is deleted from the red-black tree (CLRS deletion with
   successor exchange and delete-fixup; the exchange does not move anything
   in the sequence), and the root key is moved to the front of the sequence.
   Colour handling is textbook CLRS RB-DELETE / RB-DELETE-FIXUP: the
   successor takes the deleted node's place and colour, and the fixup ends
   by colouring its node black, including when the replacement becomes the
   root (probed, WP3: `tree-remove/*` and the seeded corpus).

### 4.4 Re-put / lookup
No effect on order.

### 4.5 Doubling with tree slots
A tree slot splits into low and high halves, each **keeping relative order**.
For each non-empty half:
* ≤ 6 keys → becomes a plain slot (same order);
* > 6 keys and the other half is non-empty → rebuilt as a tree from its
  current order exactly as §4.1 (root moved to front);
* > 6 keys and the other half empty → stays the same tree, order unchanged.

A tree of ≤ 6 keys whose keys all go to one half becomes a plain slot like
any other half of ≤ 6 keys (probed, WP3: seeded corpus).

### 4.6 Not required
Tie-breaking for keys whose `compareTo` is 0 while not equal (would consult
class names and identity hashes — nondeterministic); not reachable with
String, Long, Integer, COSObjectKey.

---

## 5. `ConcurrentHashMap.newKeySet()` (single thread) — `dirListing` order

Differences from §3–4 (all *verify by probe*; the existing differential
corpus pins them):

* mixed hash s(k) additionally masked to non-negative (AND 0x7FFFFFFF);
* the table appears on the first `add` with capacity 16;
* growth: after adding a **new** key, while size ≥ limit(C) (note **≥**, not
  >), capacity doubles; removals never shrink;
* `add` of a new key into a plain slot appends at the end;
* crowded-slot rule: let *b* be, for an `add`, the 1-based position at which an
  existing equal key was found in its plain slot, or the slot's length before
  appending a new key; if b ≥ 8 the crowded rule fires — **even when the key
  was already present**:
  * if C < 64 the table grows to the smallest power-of-two capacity whose
    limit is ≥ the smallest power of two ≥ (3·C + 1) — in practice **×8**
    (16 → 128, 32 → 256) — and no tree is made. The growth is repeated
    doublings, each splitting slots by the tail rule below, and the crowded
    rule is applied **before** the size check of the same `add` (probed,
    WP3: `equal-hashes/*`, `re-add/*`, seeded corpus);
  * otherwise the slot becomes a tree slot, **keeping its sequence order**;
* doubling splits each plain slot as follows: find the longest *tail* of the
  slot sequence whose keys all go to the same half; that tail keeps its order
  and stays at the end of its half; every key before the tail is placed at the
  **front** of its half in turn, so those keys end up in **reverse** order
  ahead of the tail. (Example: sequence A(low) B(low) C(high) → low = B, A;
  high = C. Sequence A(low) B(high) C(low) D(low) → low = A, C, D; high = B.)
* a tree slot iterates in its own sequence, to which a **new key is added at the
  front**; the red-black tree (same ordering and CLRS algorithms as §4, mixed
  hash non-negative) only decides removals: on `remove`, the key leaves the
  sequence; if the tree before the removal is "small" (same test as §4.3) the
  slot turns into a plain slot in the current order, otherwise the key is
  deleted from the tree (no reordering of the sequence — no root-to-front);
* doubling a tree slot splits it in order; a half with ≤ 6 keys becomes plain,
  order unchanged. When both halves are non-empty, a half with more than 6
  keys is a re-built tree. When every key goes to one half and there are more
  than 6, the **same tree, shape included,** moves to that half, as §4.5 says
  for `HashMap`. Rebuilding would change later "small tree" decisions (probed,
  WP3: full local corpus seed 2001 case 8613, committed as
  `concurrent-set-regressions.tsv.gz`);
* `addAll(c)` (how Oak opens a directory listing) is one `add` per element in
  c's order (probed, WP3: `add-all/listing`);
* iteration: slots ascending, each slot's sequence.

froe consumers then apply Oak's history (open with `addAll` of the stored
listing in order, buffer copied in its own fresh set's order, deletes), which
is consumer logic, not part of this spec.

---

## 6. `Set.of` / `Set.copyOf` and the per-JVM salt

* `Set.copyOf(c)` (c not already an immutable set) = `Set.of(` the elements of
  `new HashSet(c)` (§3.1 sizing) in that set's iteration order `)`;
  empty → the empty set.
* `Set.of` with 1 element iterates that element. With 2 elements `(e0, e1)`:
  either `e0, e1` or `e1, e0`, fixed per JVM run.
* With n ≥ 3 distinct elements: a table of 2n positions; elements are placed
  in argument order, each at position floorMod(h(e), 2n), moving to the next
  higher position (wrapping to 0) while occupied. Iteration walks the
  positions cyclically from a per-JVM start position in a per-JVM direction,
  **advancing before reading** and skipping empty positions.
* The start and direction come from a 32-bit per-JVM value (the **salt**)
  drawn at JVM start from the clock: the direction is ascending when the salt
  is even, descending when odd; the start position is
  floor(salt × 2n / 2^32). The walk advances before each read in its
  direction, so the start position is read **last** in either direction
  (probed for odd salts, WP3: 50 local launches, 23 even and 27 odd, each
  launch's 329 orders explained by one value). The two-element case is
  reversed (`e1, e0`) exactly when the salt is even. Observed: the salt differs on every JVM launch
  (16 launches gave 16 different salts, both parities) — so **Oak's own output
  is nondeterministic here**.
* **froe's choice:** reproduce the JVM whose salt is **0**. Under the
  owner's policy for start-up and thread-timing races (produce one real Oak
  outcome rather than refuse), this is one valid outcome of the image's JVM,
  not a claim about every launch. Two elements
  iterate `e1, e0`; n ≥ 3 iterate positions 1, 2, …, 2n−1, then 0 (ascending).
  This is an order real JVMs produce: in the probe run below, salts
  416785548, 615113896 and 384399240 (start position 0, ascending) printed
  exactly the salt-0 order. The persisted `indexRules` order of an old-format
  index definition (`old_format.rs`) depends on this.

Probe record (image JDK 21.0.10, `Set.of("a","b","c","f","\`")`, table 10,
positions a7 b8 c9 f2 \`6): salt-0 order `[f, \`, a, b, c]`; `Set.of("a","b")`
salt-0 order `[b, a]`.

---

## 7. `toString` formats (Javadoc `AbstractMap#toString`, `AbstractCollection#toString`)

* Map: `{` + entries in iteration order as `key=value`, separated by `", "`
  (comma, space) + `}`; empty map `{}`. Keys/values via `String.valueOf`
  (`null` → `null`); an entry that is the map itself prints `(this Map)`.
* Collection (lists, sets): `[` + elements separated by `", "` + `]`; empty
  `[]`; self-reference `(this Collection)`.
* Nested values recurse with their own `toString` (numbers via
  `Double.toString`, dates via `Date.toString` — specified elsewhere).
* Consumer messages: `Unknown parameters: {k=v, …}` (Lucene
  `AbstractAnalysisFactory`), AMF objects/arrays (Tika FLV metadata).

---

## 8. Public references

* Javadoc JDK 21: `java.util.HashMap` (class description: load factor 0.75,
  initial capacity 16, "no guarantees as to the order"), `HashMap(int)`,
  `HashMap(Map)`, `HashMap.newHashMap(int)` (JDK 19+, expected-size sizing),
  `HashSet(Collection)`, `ConcurrentHashMap.newKeySet()`, `Set.of`,
  `Set.copyOf` ("iteration order is unspecified and is subject to change"),
  `AbstractMap#toString`, `AbstractCollection#toString`,
  `String#hashCode`, `String#compareTo`, `Long#hashCode`, `Integer#hashCode`.
* JDK-8186958 (JDK 19: `newHashMap`, ceil-based sizing of copies) — release note.
* Cormen, Leiserson, Rivest, Stein, *Introduction to Algorithms*, ch. 13
  (red-black trees: rotations, RB-INSERT-FIXUP, RB-DELETE / RB-DELETE-FIXUP).
* PDFBox `COSObjectKey` (Apache-2.0) for that key's hash/compare.

---

## 9. Black-box probe plan

All probes run in the pinned image (`timeout 300 podman run --rm --pull=never
--entrypoint sh apache/sling@sha256:8722cd66… -c '…'`, `java Probe.java`).
Each probe replays an operation script and prints iteration orders; the
implementation is differential-tested against the printed orders.

1. **Operation-script replayer, HashMap/HashSet** — script lines `+key`
   (put/add), `-key` (remove), `c` (clear), `s+key` (put into a side map),
   `a` (putAll side map, then reset it), `n` (fresh map), `N<cap>` (fresh
   presized map), `C` (replace with copy `new HashMap(map)`), `=` (print keys
   joined by `,`). Key types: String, Long, Integer, COSObjectKey-like
   (number.generation with the §2 hash). The repo already holds two such
   generators — `tests/fixtures/tika/generator/GenPdfParser.java hashmap`
   (400 random scenarios, `Random(20261209)`, Long and COSObjectKey keys,
   puts, removes, putAll, clear, 60-put bursts for deep tree slots) and the
   font `HashOrder.java` vectors (Integer keys, thousands of colliding keys,
   repeated resizes, trees split / rebuilt / reverted; String keys of equal
   hash ordered by compareTo). Regenerate them and add:
   * String corpora: real-ish names (node names, privilege names, Lucene file
     names, property names), all one-to-three-letter strings, "Aa"/"BB"
     words of length 2…12 (2^k equal hashes), strings with surrogates,
     strings differing only above bit 16 of the hash;
   * crafted tree cases: ≥ 9 keys in one slot at capacity 64/128 inserted in
     ascending, descending and shuffled tree order; removals hitting each
     "small tree" condition of §4.3 and the root itself; doublings producing
     halves of 6, 7, 0 keys;
   * sizing: copies and `new HashSet(collection)` of sizes 0…100 (detects
     ceil vs floor+1 at 6, 12, 24, 48…); `new HashMap(0|1|2|3|250)`;
     `putAll` into non-empty maps of every size relation; `clear` followed by
     inserts.
2. **ConcurrentHashMap key set** — `tests/fixtures/java-concurrent-hash-set/ChmProbe.java`
   with scripts from `gen_ops.py` (`lucene`: 760 Lucene file names with random
   add/remove, `growing`, `colliding`: "Aa"/"BB" words forcing the ×8 presize
   and tree slots). Add: re-adding an existing key at position ≥ 8 of a plain
   slot; removals from tree slots of each shape; splits with every tail shape.
3. **Set.of / Set.copyOf salt.** No reflection into JDK internals (process.md
   §2.1 forbids it in probes). Print `Set.of(...)` / `Set.copyOf(...)`
   orders for sets of sizes 2…40, in one file per JVM launch, over ≥ 50
   launches, and check **consistency**: every order of one launch is
   explained by **one** start-up value under the model of §6, and some
   launches are explained by the value 0 (the salt-0 order froe
   reproduces). WP3 committed two launches
   (`immutable-set-launch-{1,2}.tsv.gz`) and ran 50 locally.
4. **toString** — maps/lists with null, nested, empty, self-reference.

Expected differential acceptance: every printed order identical, every
scenario.

---

## 10. Existing froe tests and fixtures that must keep passing

* `crates/froe/src/java_hash/probe_tests.rs` — the WP3 probe corpus
  (`tests/fixtures/clean-room/wp3-hash-collections/`): hand-picked and seeded
  `HashMap`/`HashSet` and key-set scripts, the key-set regression case, and
  the recorded `pdf-parser.pack.zip` `hashmap.txt` scenarios. It replaces the
  deleted R-entry tests `java_hash/tests.rs`,
  `tika/pdf/parser/java_map/tests.rs`, `tika/pdf/font/java_hash.rs` and
  `tika/jlang/hash_map/tests.rs`.
* `crates/froe/src/java_hash/long_tests.rs` — `HashSet<Long>` orders printed by
  the image's JDK, including the 231-value table of
  `fixtures/lucene-4-7-table-compressed` (tree slot split by resizes).
* `crates/froe/src/java_hash/concurrent_set.rs` tests +
  `crates/froe/tests/fixtures/java-concurrent-hash-set/{lucene,growing,colliding}.{ops,orders}`.
* `crates/froe/src/java_hash/immutable_set.rs` tests (salt-0 orders and
  the per-launch consistency check of §9.3).
* `crates/froe/src/java_hash/to_string.rs` tests (§7).
* `crates/froe/src/hashing.rs` tests.
* Consumers: `writer/content_edit/tree/session_order_tests.rs`,
  `writer/content_edit/users/tests/{membership,calls}.rs` (60-ID map, tree-slot
  members printed by the image), `writer/content_edit/system/tests.rs`,
  `writer/content_edit/index_maintenance/lifecycle_tests.rs`,
  `writer/content_edit/version/tests/auto.rs`,
  `writer/index/lucene_data_store/tests.rs`, Lucene codec fixtures, Tika
  `flv.zip` / `mime.zip` / PDF font and parser fixtures.

Risks to carry into implementation:
* `docs/analysis/write-registration-and-blobs.md` §0.3 and its loop-2 text
  state the pre-JDK-19 copy sizing `floor(N/0.75f + 1)`; JDK 21 uses
  `ceil(N/0.75)` (froe's code and test follow JDK 21). Probe and trust the probe.
* `index/lucene/analysis/custom/arguments.rs` and `index/lucene/analysis/language/args.rs`
  do not model tree slots / print in name order respectively — known accepted
  deviations, not to be "fixed" silently.

---

## 11. Acceptance criteria

1. A single implementation (one module, generic over the key types of §2)
   replaces the four froe reimplementations; all consumers in §1 use it.
2. Every scenario of the probe corpora in §9 (regenerated in the image)
   reproduces byte-identical orders, including tree-slot scenarios.
3. All tests and fixtures of §10 pass unchanged.
4. `Set.copyOf` reproduces the salt-0 order; the reflection probe confirms
   the §6 model for every observed salt.
5. `toString` output matches §7 for the probe corpus.
6. No source of the implementation is derived from JDK source; the
   implementer worked only from this document, the cited public references
   and probe output.
