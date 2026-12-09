# Lucene collation keys: `CollationKeyFilterFactory` over the JDK's `RuleBasedCollator`

`CollationKeyFilterFactory` (name `collationKey`) replaces every term with a
sortable encoding of `java.text.Collator.getCollationKey(term).toByteArray()`.
Its output therefore depends on the JVM, not on Lucene: the collator is the
JDK's own `java.text.RuleBasedCollator`. The port reproduces the consumer build:
Lucene 4.7.2 (`analyzers-common`, as embedded in `oak-lucene` 1.90.0) running on
the Temurin JDK 21.0.10 of the digest-pinned Sling image
(`docker.io/apache/sling@sha256:8722cd66…`).

Code: `crates/froe/src/index/lucene/analysis/custom/filters/collation/`.

## 1. Sources

| Behaviour | Java source |
| --- | --- |
| Factory arguments, checks, `inform` | `org/apache/lucene/collation/CollationKeyFilterFactory.java` (4.7.2) |
| The filter | `org/apache/lucene/collation/CollationKeyFilter.java` (4.7.2) |
| Term encoding | `org/apache/lucene/util/IndexableBinaryStringTools.java` (4.7.2, core) |
| Locale collators | `java/text/Collator.getInstance`, `sun/util/locale/provider/CollatorProviderImpl`, `LocaleResources.getCollationData`, `java/util/ResourceBundle.Control.getCandidateLocales`, `java/util/Locale` (jdk21u, tag `jdk-21.0.10+7`) |
| Rule parsing | `java/text/PatternEntry.java`, `MergeCollation.java` |
| Tables | `java/text/RBTableBuilder.java`, `RBCollationTables.java`, `EntryPair.java`, `sun/text/UCompactIntArray.java`, `sun/text/ComposedCharIter.java` |
| Rule pre-normalization | `jdk/internal/icu/impl/NormalizerImpl.canonicalDecomposeWithSingleQuotation`, `getDecompose` |
| Element iteration | `java/text/CollationElementIterator.java`, `jdk/internal/icu/text/NormalizerBase.java`, `sun/text/CollatorUtilities.java` |
| Key format | `java/text/RuleBasedCollator.getCollationKey`, `RuleBasedCollationKey.toByteArray` |

The JDK sources were read for the algorithms only. The data comes from the image.

## 2. Data and its provenance

Two data files sit in `custom/data/jdk/` (see its README). Both were written inside the image by
`CollationData.java`, which is kept in
`crates/froe/tests/fixtures/lucene-custom-analysis/`
(sha256 `b7f96234316c51fd68bb4600d163e29342d6d69392bd5960dabe3ae7403812ac`).
The extractor compiles and runs with `--add-exports` and `--add-opens` for the
JDK internals it reads.

- `collation-rules.txt` (sha256 `3bfe899a6cde9c914c1cb9d6b8db0271904d9b861d320dd3ddc1535622f3d20d`):
  - `sun.util.locale.provider.CollationRules.DEFAULTRULES`;
  - for each `sun.text.resources.ext.CollationData_*` bundle in `jdk.localedata`, the tailoring that `getRules()` shows after the default rules. There are 39 bundles: `ar` to `zh_TW`, plus `sr_Latn`.

  This is OpenJDK locale data, under GPL version 2 with the Classpath
  Exception. OpenJDK derived it from Unicode/ICU collation data, so the Unicode
  licence notice in the JDK's `legal/` directory also applies.
- `collation-normalization.bin` (sha256 `6ff55062d46fbd25956a3aef6da1fb4043a2f0938eaf2f64e93630fb99f76423`). The data is Unicode 15.0 as JDK 21's ICU carries it:
  - every non-zero `UCharacter.getCombiningClass` (922 code points);
  - `Normalizer.normalize(c, NFD)` for every code point it changes (2061);
  - `Normalizer.normalize(c, NFKD)` for every code point it changes (5857).

  Hangul syllables are excluded; they decompose algorithmically. Before writing
  the file, the extractor checks two things:
  - `Normalizer2.getNFDInstance().getDecomposition(c)` equals the NFD string whenever it is not `null`;
  - `sun.text.ComposedCharIter` lists exactly the canonical decompositions in its hard-coded ranges (2060 entries).

## 3. Factory

Constructor:

1. Removes `custom`, `language`, `country`, `variant`, `strength` and `decomposition`.
2. Raises IAE `Either custom or language is required.` if neither `custom` nor `language` is given.
3. Raises IAE `Cannot specify both language and custom. …` if `custom` is given with any of `language`, `country` or `variant`.
4. Raises `Unknown parameters: {…}` for anything left over.

`inform`, in order:

1. Builds the collator:
   - **From a locale.** If `variant` is given without `country`, raises IAE `To specify variant, country is required`. Otherwise runs `Collator.getInstance(new Locale(language, country?:"", variant?:""))`.
   - **From custom rules.** Opens the resource through Oak's loader, decodes it as strict UTF-8, and runs `new RuleBasedCollator(rules)`. Malformed UTF-8 raises an IOException. A `ParseException` is wrapped as `IOException("ParseException thrown while parsing rules", e)`.

   Oak wraps any IOException as IAE `Error occurred while initializing type class …`. Runtime exceptions from the JDK parser propagate unwrapped.
2. Sets the strength: `primary`, `secondary`, `tertiary` or `identical`.
3. Sets the decomposition: `no`, `canonical` or `full`.

Both names are matched with `String.equalsIgnoreCase`, so `ſecondary` and `tertİary` are accepted. Any other name raises IAE `Invalid strength: x` or `Invalid decomposition: x`; the strength is checked first.

Default settings differ by source:

| Source | Strength | Decomposition |
| --- | --- | --- |
| Locale | tertiary | none (`CollatorProviderImpl` sets it) |
| Custom rules | tertiary | canonical |

## 4. Locale resolution

The `Locale` constructor makes three changes:

- it lower-cases the language (ASCII only);
- it upper-cases the country (ASCII only);
- it maps the old language codes `iw`, `ji` and `in` to `he`, `yi` and `id`.

The bundle is the first of the following that exists:

- `language_COUNTRY`;
- `language`;
- the root bundle, whose tailoring is empty.

Norwegian (`no`, `nb`, `nn`, including `no_NO_NY`) always reaches `no`.

Some candidates never match. Chinese script inference adds `zh_Hant…` candidates, but no such bundles exist, so `zh_MO` reaches `zh`. The constructor never sets a script, so `sr_Latn` cannot be reached.

`collation-locales.txt` records the image's `getRules()` length and hash for 8680 triples, including odd case, separators and variants. A unit test checks that resolution reproduces all of them. A second unit test builds every bundle: none falls back to the default rules.

## 5. The collator

**Rule pre-normalization.** `canonicalDecomposeWithSingleQuotation` is ported against its fixed `char[]` buffers, because it has three reachable faults (all reproduced by vectors):

- **Stale code-point length.** For code units below U+00C0 the copy loop advances by the length of the *last decomposed* code point. After a supplementary character, every following ASCII unit counts as two:
  - `< a < 𝐀b` raises `ArrayIndexOutOfBoundsException: Index 10 out of bounds for length 9`;
  - `< a < 𝐀bc` parses, having skipped the check of `c`.
- **Silently skipped copy.** A copy that does not fit is skipped, but the index still advances. The rules then fail later:
  - with `StringIndexOutOfBoundsException: Range [0, 0 + 148) out of bounds for length 147` when the string is made;
  - or with `ArrayIndexOutOfBoundsException: arraycopy: last source index 160 out of bounds for char[159]` when the buffer grows.
- **Wrong array in `mergeOrdered`.** It writes a starter into the decomposition array, and the last code point's class is read at a code-point *count* used as a char index.

Decompositions that start with rule syntax are quoted. For example, `≠` becomes `'='̸` and U+037E becomes `';'`. Hangul syllables are not decomposed.

**Parsing.** `PatternEntry.Parser` and `MergeCollation.fixEntry`/`findLastEntry` are ported literally:

- a 65536-bit "already seen" array for single characters;
- reset prefix matching with excess characters prepended to the next entry's expansion;
- `PatternEntry.equals` comparing characters only;
- every `ParseException` message (`missing char (=,;<&) : …`, `Unquoted punctuation character : 3a`, `couldn't find: &x`, the adjacent-entries message).

A quote at the very end raises `StringIndexOutOfBoundsException: Index n out of bounds for length n`.

**Tables.** The port follows `RBTableBuilder.build`:

- a trailing `@` on an entry sets French secondary ordering; a trailing `!` sets Thai/Lao swapping;
- order increments of 0x10000, 0x100 and 1;
- `maxSecOrder` and `maxTerOrder` are `short` counts of the orders before the first primary;
- contractions are stored forward and reversed (`StringBuilder.reverse` keeps surrogate pairs);
- expansions, `addComposedChars` over `ComposedCharIter`, and `commit`.

`UCompactIntArray` addresses a code point as `(cp & 0x30000) >> 16` and `cp & 0xffff`, so planes 4 to 16 alias planes 0 to 3. The mapping is keyed by `cp & 0x3ffff`.

**Iteration.** `NormalizerBase` (modes NONE, NFD, NFKD) walks the text by normalization segment. A decomposition never crosses a segment, so the port iterates the whole-string decomposition: per-code-point mappings, with each run of non-starters stably sorted by combining class.

`next()` reproduces each of these:

- an unmapped character yields `0x7fff0000` and then the character `<< 16`, with a supplementary character split into its surrogates;
- expansion buffers;
- longest-match forward contractions;
- the Thai/Lao pre-vowel swap (`makeReorderedBuffer`);
- `strengthOrder` masking.

An unmapped U+0000 in custom rules yields only `0x7fff0000`, because `swapOrder == 0`. The port does not implement `previous()`, `setOffset` or the contract flags, because keys never use them. It keeps the flag scan's out-of-bounds read.

**Key.** `getCollationKey` builds three levels, each value offset by 1:

- primaries;
- secondaries: an ignorable's secondary is offset by `maxSecOrder`, and the French reversal is applied around ignorables;
- tertiaries.

The levels are separated by `\u0000`. At `IDENTICAL` strength the key adds `\u0000` and the source, normalized to NFD or NFKD according to the decomposition (unchanged for none). `toByteArray` writes each char big-endian. `IndexableBinaryStringTools.encode` then packs 15 bits per char and adds a final char counting the full bytes in the last one.

## 6. Verification

The vectors were produced by `gen/vectors.sh` from `fixture/families_collation.py` and are kept in `crates/froe/tests/fixtures/lucene-custom-analysis/`:

| Family | Cases | What it covers |
| --- | --- | --- |
| `collation` | 121 | Factory checks; missing, classpath and malformed-UTF-8 rule files; 15 invalid rule sets; 40 valid rule sets (contractions, expansions, resets, French, Thai, quoting, decomposable and supplementary characters, the overflow quirks) over multilingual and fuzz inputs; a strength × decomposition grid on three rule sets |
| `collation-locales` | 143 | Every bundle locale plus fallback and variant locales over the corpus, language samples and fuzz; a strength × decomposition grid for `en`, `fr`, `th`, `da`, `ja`, `zh_TW`, `vi` and `el` through the keyword tokenizer |

Both families and the unit tests pass.

## 7. Limits

These paths are ported, but no vector reaches them:

- Orders past 32767 primaries wrap as Java's `int` does. The rare Java `NullPointerException` (a contraction lookup when no contraction table exists) is reported as an `ArrayIndexOutOfBoundsException` instead.
- Lone surrogates cannot reach custom rules, because rule files are strict UTF-8. The surrogate-specific branches are therefore ported but unexercised.
