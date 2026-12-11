# Clean-room spec: `java.text.Bidi` as PDFBox 2.0.35's text stripper uses it

Target: Temurin 21.0.10 in the pinned image. `java.text.Bidi` delegates to the JDK's internal
copy of ICU4J's bidi engine (ICU data level: Unicode 15.0). Behavioural only; *(verify by
probe)* marks dirty-room knowledge.

## 1. Scope

Consumers (`crates/froe/src/tika/pdf/text/`):

1. `normalize.rs` → `PDFTextStripper.handleDirection(word)` (PDFBox, Apache-2.0; its logic is
   kept in froe and is not part of this spec). It needs, for one "word" string (any UTF-16,
   may contain paragraph separators, controls, isolates, embeddings, brackets, lone surrogates):
   - `new Bidi(word, Bidi.DIRECTION_DEFAULT_LEFT_TO_RIGHT)`;
   - `isMixed()`, `getBaseLevel()`;
   - `getRunCount()`, `getRunStart(i)`, `getRunLimit(i)`, `getRunLevel(i)`;
   - static `Bidi.reorderVisually(byte[] levels, 0, Object[] runs, 0, count)`;
   - `Character.isMirrored(int)` and PDFBox's own `BidiMirroring.txt` map (PDFBox resource,
     Unicode data) for mirroring characters in odd-level runs.
2. `write.rs` → `TextPosition.getVisuallyOrderedUnicode` uses only
   `Character.getDirectionality` (R / AL test), not `Bidi`.

Not needed: other constructors (`AttributedCharacterIterator`, embeddings array),
`createLineBidi`, `getLevelAt` (internal use only), `baseIsLeftToRight`, `requiresBidi`.

## 2. Required behaviour

### 2.1 Algorithm

The Unicode Bidirectional Algorithm, **UAX #9 revision for Unicode 15.0 (revision 46)**,
as implemented by ICU (ICU4J 72-era engine in default reordering mode, no options):

- P2/P3 paragraph level with `DIRECTION_DEFAULT_LEFT_TO_RIGHT`: level of the first strong
  character (L → 0, R/AL → 1), skipping characters between an isolate initiator and its
  matching PDI; 0 if none.
- X1–X10 explicit embeddings, overrides and isolates (max depth 125), W1–W7, N0 (paired
  brackets, BD16, using `Bidi_Paired_Bracket` / `Bidi_Paired_Bracket_Type` **with canonical
  equivalents** U+2329/U+232A ≡ U+3008/U+3009), N1–N2, I1–I2, L1 (trailing whitespace,
  isolate formatting characters, segment/paragraph separators reset to the paragraph level;
  the whole text is one line).
- Characters removed by X9 (embedding/override controls, BN) receive levels as ICU assigns
  them (ICU does not remove them; they take the level of the preceding character or the
  paragraph level) *(verify by probe; this is visible in run boundaries)*.
  *Amended after WP10 by probe (`hand`, `pairs`):* they take the level of the **next** kept
  character (the paragraph separator included), else the paragraph level at the end of the
  text.
- **Multiple paragraphs**: a B character (U+000A, U+000D, U+001C–U+001E, U+0085, U+2029) ends a
  paragraph; each paragraph gets its own P2/P3 level; the separator takes its paragraph's
  level. Probe result: `"אa bב"` → `getBaseLevel()==1` (the **first**
  paragraph's level), runs `[0,1)L1 [1,2)L2 [2,3)L1 [3,4)L0 [4,5)L1`, `isMixed()==true`.
  CR LF counts as one separator. *Amended after WP10 by probe:* paragraphs are not resolved
  independently; the previous paragraph leaks into the next one's first isolating run
  sequence (§2.4).
- Unpaired surrogates are treated as their own code units with the class the data gives
  (default L) *(verify)*.

### 2.2 API results

- `getBaseLevel()`: paragraph level of the first paragraph.
- `isMixed()`: true unless all levels are equal and of the same direction as the base, i.e.
  not (all characters LTR at even levels with base LTR) and not (all RTL)
  *(verify by probe on: all-RTL text (levels all 1) → not mixed; text whose levels are all 2 →
  check)*. *Amended after WP10 by probe:* decided by the classes present, not by the levels
  (§2.4). For example, an AN in an LTR paragraph whose text holds no possibly-neutral class
  anywhere is not mixed and
  stays at level 0, where I1 would give 2 (`hand/5/ltr`, `١` alone). A text that is not mixed
  keeps every character at its paragraph's level and is one run `[0, length)` at the base
  level, whatever the paragraphs' levels.
- Runs: maximal logical-order sequences of equal resolved level (after L1). Example:
  `"abc אב (12) ג"` → base 0, mixed, runs `[0,4)L0 [4,8)L1 [8,10)L2 [10,13)L1`.
- `reorderVisually(levels, …, objects, …)`: L2 — reverse every maximal sequence at or above each
  level from the highest level down to the lowest odd level (UAX #9 L2; Javadoc of
  `Bidi.reorderVisually`).

### 2.3 Character data

- Bidi classes: ICU's `Bidi_Class` for Unicode 15.0, including the **default classes of
  unassigned code points** (R in Hebrew/… ranges, AL in Arabic ranges, ET for U+20A0–U+20CF,
  BN for noncharacters/default-ignorables) — i.e. `DerivedBidiClass.txt` 15.0, not
  `UnicodeData.txt` alone.
- Kept data: `crates/froe/src/tika/pdf/text/bidi/tables.rs` (bidi classes, paired brackets,
  `Character.isMirrored`, PDFBox mirroring map — dumped in the image by
  `tests/fixtures/tika/generator/PdfBidiVectors.java`) and
  `crates/froe/src/tika/pdf/font_data/unicode/directionality.rs` (its `ICU` table, dumped by
  `PdfFontDataTables.java`; WP1 removed its `CHARACTER` table, which `java::unicode` answers). These are black-box dumps of Unicode data → "data, kept".
- *Amended after WP10:* those tables were deleted unread with R30 (lead decision). The
  rewrite regenerates its data from the UCD 15.0 files with
  `tests/fixtures/clean-room/wp10-bidi/make-bidi-tables.sh`:
  `crates/froe/src/java/bidi/{classes,brackets}.txt` and
  `crates/froe/src/tika/pdf/text/bidi-mirroring.txt`. The probe's `classes` sweep (every code
  point's level signature) and `brackets` sweep agree with it everywhere.

### 2.4 Probe findings folded in after WP10

Settled by `wp10-bidi/BidiProbe.java` (public API only); case ids are in the vector files
there (`questions/wp10.md`).

- **Overall direction (`isLeftToRight`, `isRightToLeft`, `isMixed`)** is decided from the set
  of classes present:
  - Left-to-right unless an R, AL, RLE, RLO or RLI is present, or an AN together with a
    possibly-neutral class anywhere in the text (not necessarily adjacent).
  - Right-to-left unless an L, EN, AN, LRE, LRO or LRI is present.
  - Mixed otherwise.

  What counts as present:
  - **Text without any explicit formatting character:** every class, and the parity (L or R)
    of every paragraph's level.
  - **Text with one:** the base level's parity; then, per code point:
    - BN for what X9 removes;
    - LRI/RLI for an isolate initiator (FSI by its resolution, even under an override);
    - otherwise its type after overrides.

    A kept character adds its level's parity where its level differs from the previous kept
    character's in the paragraph (the paragraph level before the first). Isolate initiators
    and PDIs always add theirs. A paragraph separator adds no parity.
  - **A supplementary code point** adds BN (its lead surrogate).
  - **A pending FSI** is one that a paragraph separator leaves open, when another paragraph
    follows and no strong character follows it in its own paragraph.
    - It adds the class of the first L/LRE/LRO (as LRI) or R/AL (as RLI) after it anywhere in
      the text, else FSI.
    - The parities of its paragraph are taken from levels computed as if the FSI had that
      direction (the paragraph's direction when nothing was found). The levels reported stay
      those of the ordinary FSI rule.
    - While any paragraph leaves an FSI pending, every later paragraph with an even level
      lends L, and every LRE and LRO in the text lends its own class. Odd-level paragraphs,
      RLE and RLO lend nothing.
    - These rules were fitted on the `fsigrid` grid (342,720 cases, 0 divergences;
      `bidi-fsigrid-step19.tsv.gz`) and held on two 10^6 fuzz runs (seeds 20261214, 20261215).
- **Context across a paragraph separator.** Let `across` be the direction of the higher of
  (a) the first isolating run sequence's level and (b) the previous kept character's level,
  across the separator.
  - **W2 and W7** start from the direction of the previous kept character's own level in a
    text with no explicit formatting character, and from sos (paragraph-local) otherwise.
  - **sos itself is `across`** when characters X9 removes open the paragraph, or its first
    character is supplementary.
  - **Nonspacing marks opening the sequence** take `across` when it equals sos, else they
    become ON. Either way this happens only after W7, so W2–W7 do not see them as strong.
  - **N0's embedding direction** is the previous paragraph's level direction, in a text with
    no explicit formatting character.
- **Isolate controls under an override** keep their own type (LRI/RLI/PDI). A PDI takes the
  level of the entry it returns to.
- **Paired brackets (N0):**
  - There is no stack limit: 300 nested pairs still pair.
  - A bracket is recognised by its original class (ON) even where LRO/RLO has overridden it
    (BidiCharacterTest lines 65–80).
  - A nonspacing mark after a resolved bracket stays ON (from W1) and is resolved by N1/N2,
    unlike UAX #9 N0's last step (lines 83–86).
  - U+2329/U+232A and U+3008/U+3009 pair with each other. An U+2329 or U+3008 that its own
    closing bracket closes around no strong type stays open for the equivalent closing
    bracket (`ב〈!〉א〉b`).
- **BidiCharacterTest.txt 15.0 (D2):** with the points above, the image's levels, runs and
  order agree with froe on all 91,707 lines under the three paragraph directions.

## 3. Permissive crate assessment

`unicode-bidi` (MIT/Apache-2.0) implements UAX #9 including isolates and N0 brackets and
passes the Unicode conformance files `BidiTest.txt` / `BidiCharacterTest.txt`. Its
`BidiDataSource` trait allows plugging in froe's dumped class table, which removes the
Unicode-version mismatch. Remaining risks to check differentially:

- X9-removed characters' levels (ICU vs `unicode-bidi` conventions differ; conformance tests
  ignore them, PDFBox's runs do not);
- multi-paragraph base level and run splitting across paragraphs (`unicode-bidi` exposes
  per-paragraph results; the caller must stitch runs together);
- bracket canonical equivalence and bracket-pair limit (ICU caps the pair stack; verify count)
  *(amended after WP10 by probe: no limit observed, §2.4)*;
- overflow behaviour beyond depth 125 and lone surrogates (`unicode-bidi` works on `&str` or
  UTF-16 slices since 0.3.13 — check its handling of unpaired surrogates).

`icu_properties` (Unicode-3.0) can supply class/bracket data but has no reordering engine.
Porting upstream **ICU4J** (`com.ibm.icu.text.Bidi`, Unicode-3.0 licence) instead of the JDK
copy is also a permissive route, with the same behaviour expected *(verify)*.

## 4. Public references

- UAX #9 rev 46 (Unicode 15.0), BidiTest.txt / BidiCharacterTest.txt 15.0,
  DerivedBidiClass.txt, BidiBrackets.txt, BidiMirroring.txt 15.0.
- Javadoc JDK 21 `java.text.Bidi`, `Character.getDirectionality`, `Character.isMirrored`.
- PDFBox 2.0.35 `PDFTextStripper.handleDirection` (Apache-2.0).

## 5. Black-box probe plan

- **D1** the existing generator `PdfBidiVectors.java`: pools of code points per class plus the
  crafted alphabet (`)`, `[`, `]`, U+2329, U+3009, RLE, PDF, RLO, RLI, FSI, PDI, alef, Arabic
  digits, U+066B, `-`, `$`, `,`, a Hebrew point, CR, `<`, U+10800); exhaustive short strings and
  50,000 seeded random strings; record base level, isMixed, runs, and `handleDirection` output.
- **D2** `BidiCharacterTest.txt` 15.0 lines run through `java.text.Bidi` (paragraph direction
  per line mapped to the three constructors' flags) to list where the JDK deviates from the
  reference (expected: none except X9-removed levels, which the reference marks `x`).
- **D3** multi-paragraph strings, deep embedding stacks (>125), >63 bracket pairs, lone
  surrogates.

## 6. Existing froe tests/fixtures

- `crates/froe/src/tika/pdf/text/bidi/tests.rs` with `tika/pdf-text/bidi-vectors.txt`
  (inside `pdf-text.pack.zip`): pools, digests per 1000 lines, samples. *(Amended after WP10:
  that test file was deleted with R30. `crates/froe/src/tika/pdf/text/bidi.rs` now checks the
  file's `LINE` samples, and `crates/froe/src/java/bidi/tests.rs` replays the
  `tests/fixtures/clean-room/wp10-bidi/` corpus.)*
- `crates/froe/src/tika/pdf/font_data/unicode/tests.rs` (directionality / font-data vectors).
- PDF text extraction fixtures that contain RTL text (tika pdf-text family).

## 7. Acceptance criteria

1. `bidi-vectors.txt` digests all match; font-data tests pass. *Amended after WP10:* the
   digests need the deleted dirty-room generator to redraw their strings. froe checks the
   541 full `LINE` samples of that file (all match) and the WP10 probe corpus instead.
2. D2/D3 show no diffs other than those already accepted.
3. Implementation is either an independent UAX #9 implementation, `unicode-bidi` with froe's
   data source, or a port of upstream ICU4J — not of the JDK copy.
